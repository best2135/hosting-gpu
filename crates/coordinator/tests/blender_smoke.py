#!/usr/bin/env python3
"""Run with Blender 5 and Python websockets installed.

    cargo build -p coordinator
    python3 crates/coordinator/tests/blender_smoke.py target/debug/coordinator
"""

import argparse
import asyncio
from contextlib import contextmanager
import hashlib
import io
import json
import os
from pathlib import Path
import re
import signal
import struct
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
import uuid
import zipfile

import websockets
from websockets.sync.client import connect

HTTP = urllib.request.build_opener(urllib.request.ProxyHandler({}))

SCENE = """
import bpy
scene = bpy.context.scene
scene.render.engine = 'CYCLES'
scene.cycles.samples = 1
scene.cycles.use_denoising = False
scene.render.resolution_x = scene.render.resolution_y = 32
scene.render.resolution_percentage = 100
bpy.ops.wm.save_as_mainfile(filepath={destination!r})
"""

SELECT_DEVICE = """
import bpy
prefs = bpy.context.preferences.addons['cycles'].preferences
scene = bpy.context.scene
scene.cycles.device = 'CPU'
for backend in ('OPTIX', 'CUDA', 'HIP', 'METAL'):
    try:
        prefs.compute_device_type = backend
        prefs.refresh_devices()
        devices = [dev for dev in prefs.devices if dev.type == backend]
        if devices:
            for dev in prefs.devices:
                dev.use = dev == devices[0]
            scene.cycles.device = 'GPU'
            print('Smoke test selected', backend, devices[0].name, flush=True)
            break
    except (TypeError, RuntimeError):
        continue
"""

HOST_SPEC = {
    "hostname": "blender-smoke-test",
    "os": sys.platform,
    "kernel": os.uname().release,
    "agent_version": "test",
    "cpu": {"model": "test", "physical_cores": 1, "threads": 1, "max_mhz": 0},
    "ram_bytes": 0,
    "disks": [],
    "gpus": [{
        "index": 0, "uuid": "smoke-test-gpu", "name": "CUDA device 0", "vendor": "nvidia",
        "vram_bytes": 0, "driver_version": "", "cuda_version": None, "power_limit_w": None,
    }],
    "engines": [{"engine": "blender", "version": "5", "path": "blender"}],
}


def http(base, path, method="GET", body=None, status=200):
    headers = {}
    if isinstance(body, (dict, list)):
        body = json.dumps(body).encode()
        headers["Content-Type"] = "application/json"
    elif body is not None:
        headers["Content-Type"] = "application/octet-stream"
    request = urllib.request.Request(base + path, data=body, method=method, headers=headers)
    try:
        response = HTTP.open(request, timeout=10)
    except urllib.error.HTTPError as error:
        response = error
    with response:
        data = response.read()
        assert response.status == status, (method, path, response.status, data[:512])
        if response.headers.get_content_type() == "application/json":
            return json.loads(data)
        return data


def upload(base, filename):
    data = filename.read_bytes()
    digest = hashlib.sha256(data).hexdigest()
    missing = http(base, "/blobs/missing", "POST", {"hashes": [digest]})["hashes"]
    if digest in missing:
        http(base, f"/blobs/{digest}", "PUT", data, status=201)
    return {"hash": digest, "size_bytes": len(data)}


async def heartbeat(send):
    while True:
        await send("telemetry", sample={
            "at": time.time_ns() // 1_000_000,
            "cpu_util_pct": 0, "ram_used_bytes": 0, "disk_free_bytes": 0,
            "net_rx_bytes_per_s": 0, "net_tx_bytes_per_s": 0, "gpus": [],
        })
        await asyncio.sleep(1)


async def render(base, root, task, send, hold):
    tags = {key: task[key] for key in ("task_id", "attempt")}
    work = root / task["task_id"]
    for entry in task["inputs"]:
        path = work / entry["rel_path"]
        path.parent.mkdir(parents=True, exist_ok=True)
        data = await asyncio.to_thread(http, base, f"/blobs/{entry['hash']}")
        assert hashlib.sha256(data).hexdigest() == entry["hash"]
        path.write_bytes(data)

    out = work / "out"
    out.mkdir()
    payload = task["payload"]
    command = ["blender", "-b", str(work / payload["blend_file"]), "--disable-autoexec"]
    if payload["scene"]:
        command += ["--scene", payload["scene"]]
    command += [
        "-o", str(out / "frame_#####"), "-F", payload["format"],
        "--python-expr", SELECT_DEVICE,
    ]
    if hold:
        command += ["--python-expr", "import time; time.sleep(60)"]
    command += ["-f", ",".join(map(str, payload["frames"]))]
    env = dict(os.environ, CUDA_VISIBLE_DEVICES=str(task["gpu_index"]))
    blender = await asyncio.create_subprocess_exec(
        *command, stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.STDOUT, env=env,
    )
    await send("task_started", **tags)
    if hold:
        await send("task_log", **tags, lines=["Blender subprocess started"])
    frames_done = 0
    lines = []
    async for raw_line in blender.stdout:
        line = raw_line.decode(errors="replace").rstrip()
        lines.append(line)
        if re.search(r"\bSaved:", line):
            frames_done += 1
            await send("task_progress", **tags, frames_done=frames_done, frame_progress=None)
    for offset in range(0, len(lines), 100):
        await send("task_log", **tags, lines=lines[offset:offset + 100])
    if await blender.wait() != 0:
        await send("task_finished", **tags, outcome={
            "result": "failed", "error": "\n".join(lines[-20:]),
        })
        raise RuntimeError("\n".join(lines[-20:]))

    outputs = []
    for path in sorted(out.glob("frame_*.png")):
        blob = await asyncio.to_thread(upload, base, path)
        outputs.append({
            "rel_path": path.relative_to(work).as_posix(),
            "frame": int(path.stem.removeprefix("frame_")),
            **blob,
        })
    assert [output["frame"] for output in outputs] == payload["frames"], lines
    await send("task_finished", **tags, outcome={"result": "succeeded", "outputs": outputs})


async def agent(base, host_id, root, hold):
    url = base.replace("http://", "ws://") + "/agent"
    async with websockets.connect(url, max_size=256 * 1024, proxy=None) as socket:
        async def send(kind, **fields):
            await socket.send(json.dumps({"type": kind, **fields}))

        await send("hello", host_id=host_id, spec=HOST_SPEC, paused=False)
        assert json.loads(await socket.recv())["type"] == "welcome"
        pulse = asyncio.create_task(heartbeat(send))
        try:
            async for text in socket:
                message = json.loads(text)
                assert message["type"] == "assign_task", message
                await render(base, root, message["assignment"], send, hold)
        finally:
            pulse.cancel()
            await asyncio.gather(pulse, return_exceptions=True)


@contextmanager
def process(argv, log_path):
    with log_path.open("w") as log:
        child = subprocess.Popen(argv, stdout=log, stderr=subprocess.STDOUT, start_new_session=True)
        try:
            yield child
        except BaseException:
            log.flush()
            print(f"--- {log_path.name} ---\n{log_path.read_text()}", file=sys.stderr)
            raise
        finally:
            if child.poll() is None:
                os.killpg(child.pid, signal.SIGKILL)
            child.wait(timeout=10)


def wait_for(predicate, child, label, timeout=90):
    until = time.monotonic() + timeout
    while time.monotonic() < until:
        assert child.poll() is None, (label, child.returncode)
        value = predicate()
        if value:
            return value
        time.sleep(0.1)
    raise TimeoutError(label)


def run(coordinator, port, root):
    base = f"http://127.0.0.1:{port}/api"
    login = f"blender-test-{uuid.uuid4()}"
    destination = root / "tiny.blend"
    with (root / "scene.log").open("w") as log:
        subprocess.run(
            ["blender", "-b", "--factory-startup", "--python-exit-code", "1",
             "--python-expr", SCENE.format(destination=str(destination))],
            stdout=log, stderr=subprocess.STDOUT, check=True, timeout=60,
        )

    def ready():
        try:
            return http(base, "/me")["login"] == login
        except urllib.error.URLError:
            return False

    def submit(blob, host_id, frames):
        return http(base, "/jobs", "POST", {
            "name": "Blender smoke test",
            "spec": {
                "engine": "blender", "blend_file": "tiny.blend", "scene": None,
                "frames": frames, "chunk_size": 2, "format": "PNG", "device": "auto",
            },
            "inputs": [{"rel_path": "tiny.blend", **blob}],
            "target_hosts": [host_id],
        }, status=201)["id"]

    def run_agent(host, hold=False):
        command = [sys.executable, __file__, "--agent", base, host, str(root)]
        if hold:
            command.append("--hold")
        return process(command, root / ("interrupted-agent.log" if hold else "render-agent.log"))

    command = [str(coordinator), "--listen", f"127.0.0.1:{port}", "--dev-user", login,
               "--db", str(root / "coordinator.db"), "--data-dir", str(root / "data")]
    with process(command, root / "coordinator.log") as server:
        wait_for(ready, server, "coordinator listening", timeout=10)
        blob = upload(base, destination)
        render_host = str(uuid.uuid4())
        job_id = submit(blob, render_host, "1-4")
        job_path = f"/jobs/{job_id}"

        def completed():
            detail = http(base, job_path)
            assert detail["job"]["status"] != "failed", detail
            return detail if detail["job"]["status"] == "succeeded" else None

        with run_agent(render_host) as worker:
            detail = wait_for(completed, worker, "four-frame Blender render")
            assert detail["job"]["frames_done"] == 4
            assert [(task["status"], task["frames_done"]) for task in detail["tasks"]] == [
                ("succeeded", 2), ("succeeded", 2),
            ]
            assert [artifact["frame"] for artifact in detail["artifacts"]] == [1, 2, 3, 4]
            with zipfile.ZipFile(io.BytesIO(http(base, job_path + "/outputs.zip"))) as archive:
                names = [f"out/frame_{frame:05}.png" for frame in range(1, 5)]
                assert archive.namelist() == names
                for name, artifact in zip(names, detail["artifacts"], strict=True):
                    png = archive.read(name)
                    assert png[:8] == b"\x89PNG\r\n\x1a\n"
                    assert struct.unpack(">II", png[16:24]) == (32, 32)
                    assert hashlib.sha256(png).hexdigest() == artifact["hash"]
            first_log = http(base, f"/tasks/{detail['tasks'][0]['id']}/log").decode()
            device = next((line for line in first_log.splitlines() if "Smoke test selected" in line), "CPU fallback")
            print(f"GET /api{job_path} -> succeeded; tasks: succeeded, succeeded; frames: 4")
            print(f"outputs.zip -> {', '.join(names)} (32×32 PNGs); {device}")

        interrupted_host = str(uuid.uuid4())
        interrupted_id = submit(blob, interrupted_host, "5-6")
        interrupted_path = f"/jobs/{interrupted_id}"

        def running():
            task = http(base, interrupted_path)["tasks"][0]
            if task["status"] == "running" and http(base, f"/tasks/{task['id']}/log"):
                return task
            return None

        with run_agent(interrupted_host, hold=True) as worker:
            before = wait_for(running, worker, "second job running Blender", timeout=15)
            os.killpg(worker.pid, signal.SIGKILL)
            assert worker.wait(timeout=10) == -signal.SIGKILL

        def requeued():
            task = http(base, interrupted_path)["tasks"][0]
            return task if task["status"] == "queued" else None

        after = wait_for(requeued, server, "interrupted job requeued", timeout=15)
        assert after["id"] == before["id"]
        assert after["attempt"] == before["attempt"] + 1
        assert after["failed_on"] == []
        assert http(base, f"/tasks/{after['id']}/log") == b""
        print(f"Agent SIGKILL -> task {after['id']} requeued, attempt {before['attempt']} -> {after['attempt']}, failed_on=[]")

        with connect(base.replace("http://", "ws://") + "/events", proxy=None) as browser:
            snapshot = json.loads(browser.recv(timeout=10))
            assert snapshot["type"] == "snapshot"
            assert {job["id"]: job["status"] for job in snapshot["jobs"]} == {
                job_id: "succeeded", interrupted_id: "queued",
            }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("coordinator", type=Path, nargs="?")
    parser.add_argument("--port", type=int, default=7440, choices=range(7440, 7450))
    parser.add_argument("--agent", nargs=3, metavar=("URL", "HOST_ID", "WORK_DIR"))
    parser.add_argument("--hold", action="store_true")
    args = parser.parse_args()
    if args.agent:
        base, host_id, directory = args.agent
        asyncio.run(agent(base, host_id, Path(directory), args.hold))
    elif args.coordinator:
        with tempfile.TemporaryDirectory(prefix="hosting-gpu-blender-") as temp:
            run(args.coordinator.resolve(), args.port, Path(temp))
    else:
        parser.error("provide the path to the coordinator binary")
