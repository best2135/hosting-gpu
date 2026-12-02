"""
hosting-gpu Unreal Engine 5 Movie Render Queue (MRQ) Submitter.

Run from the Unreal Engine 5 Editor Python console or an Editor Utility Widget:

    import hosting_gpu_ue5
    hosting_gpu_ue5.submit_mrq_job(
        coordinator_url="http://127.0.0.1:7420",
        sequence="/Game/Cinematics/Shot01",
        config="/Game/Cinematics/MRQ_HighQuality",
        frames="1-120",
        chunk_size=10,
    )

Or edit the defaults at the bottom of this file and execute it directly from
Tools -> Execute Python Script.
"""

from __future__ import annotations

import hashlib
import json
import os
import urllib.error
import urllib.parse
import urllib.request
from typing import Iterable, Optional, Sequence

try:
    import unreal  # type: ignore
except ImportError:  # Allows syntax check / CLI usage outside UE5 Editor
    unreal = None


DEFAULT_COORDINATOR_URL = "http://127.0.0.1:7420"
DEFAULT_SEQUENCE = "/Game/Cinematics/Shot01"
DEFAULT_MRQ_CONFIG = "/Game/Cinematics/MRQ_HighQuality"
DEFAULT_FRAMES = "1-120"
DEFAULT_CHUNK_SIZE = 10

CHUNK_BYTES = 1024 * 1024  # 1 MiB


def _log(message: str) -> None:
    if unreal is not None:
        unreal.log(f"[hosting-gpu] {message}")
    else:
        print(f"[hosting-gpu] {message}")


def _log_error(message: str) -> None:
    if unreal is not None:
        unreal.log_error(f"[hosting-gpu] {message}")
    else:
        print(f"[hosting-gpu] ERROR: {message}")


def _detect_project_file() -> str:
    if unreal is None:
        raise RuntimeError("project_file must be provided when running outside Unreal Editor.")
    path = unreal.Paths.get_project_file_path()
    if not path:
        raise RuntimeError("Could not detect current .uproject path from Unreal Editor.")
    return os.path.abspath(path).replace("\\", "/")


def _detect_current_map() -> str:
    if unreal is None:
        raise RuntimeError("map_path must be provided when running outside Unreal Editor.")
    world = None
    try:
        subsystem = unreal.get_editor_subsystem(unreal.UnrealEditorSubsystem)
        world = subsystem.get_editor_world()
    except Exception:
        world = None
    if world is None:
        try:
            world = unreal.EditorLevelLibrary.get_editor_world()
        except Exception:
            world = None
    if world is None:
        raise RuntimeError("Could not detect the open level map; pass map_path explicitly.")
    outer = world.get_outer()
    if outer is not None:
        return str(outer.get_path_name())
    return str(world.get_path_name()).split(".")[0]


def _detect_engine_version() -> Optional[str]:
    if unreal is None:
        return None
    try:
        raw = str(unreal.SystemLibrary.get_engine_version())
        # Typical format: "5.5.4-39772772+++UE5+Release-5.5"
        version = raw.split("-")[0].strip()
        parts = version.split(".")
        if len(parts) >= 2:
            return ".".join(parts[:2])
        return version or None
    except Exception:
        return None


def _sha256_file(path: str) -> tuple[str, int]:
    hasher = hashlib.sha256()
    size = 0
    with open(path, "rb") as fh:
        while True:
            buf = fh.read(CHUNK_BYTES)
            if not buf:
                break
            hasher.update(buf)
            size += len(buf)
    return hasher.hexdigest(), size


def _http_json(url: str, method: str, payload: dict) -> dict:
    data = json.dumps(payload).encode("utf-8")
    req = urllib.request.Request(
        url,
        data=data,
        method=method,
        headers={"Content-Type": "application/json", "Accept": "application/json"},
    )
    try:
        with urllib.request.urlopen(req, timeout=120) as resp:
            raw = resp.read().decode("utf-8")
            return json.loads(raw) if raw else {}
    except urllib.error.HTTPError as exc:
        detail = exc.read().decode("utf-8", errors="replace").strip()
        raise RuntimeError(f"HTTP {exc.code} from {url}: {detail or exc.reason}") from exc
    except urllib.error.URLError as exc:
        raise RuntimeError(f"Failed to contact coordinator {url}: {exc.reason}") from exc


def _http_put_file(url: str, path: str, size_bytes: int) -> None:
    with open(path, "rb") as fh:
        data = fh.read()
    req = urllib.request.Request(
        url,
        data=data,
        method="PUT",
        headers={
            "Content-Type": "application/octet-stream",
            "Content-Length": str(size_bytes),
        },
    )
    try:
        with urllib.request.urlopen(req, timeout=600) as resp:
            if resp.status not in (200, 201):
                raise RuntimeError(f"Unexpected upload status {resp.status} for {url}")
    except urllib.error.HTTPError as exc:
        detail = exc.read().decode("utf-8", errors="replace").strip()
        raise RuntimeError(f"Blob upload failed ({exc.code}): {detail or exc.reason}") from exc


def _upload_inputs(base_url: str, input_files: Iterable[tuple[str, str]]) -> list[dict]:
    """Hash and deduplicate optional (local_path, rel_path) input files."""
    hashed: list[tuple[str, str, str, int]] = []
    unique_by_hash: dict[str, tuple[str, int]] = {}

    for local_path, rel_path in input_files:
        norm_rel = rel_path.replace("\\", "/").lstrip("/")
        digest, size_bytes = _sha256_file(local_path)
        hashed.append((local_path, norm_rel, digest, size_bytes))
        unique_by_hash.setdefault(digest, (local_path, size_bytes))

    if not hashed:
        return []

    missing_resp = _http_json(
        f"{base_url}/api/blobs/missing",
        "POST",
        {"hashes": list(unique_by_hash.keys())},
    )
    for digest in missing_resp.get("hashes", []):
        if digest in unique_by_hash:
            local_path, size_bytes = unique_by_hash[digest]
            _log(f"Uploading blob {digest[:12]} ({size_bytes} bytes)...")
            _http_put_file(
                f"{base_url}/api/blobs/{urllib.parse.quote(digest, safe='')}",
                local_path,
                size_bytes,
            )

    return [
        {"rel_path": rel_path, "hash": digest, "size_bytes": size_bytes}
        for _, rel_path, digest, size_bytes in hashed
    ]


def submit_mrq_job(
    coordinator_url: str = DEFAULT_COORDINATOR_URL,
    job_name: Optional[str] = None,
    project_file: Optional[str] = None,
    map_path: Optional[str] = None,
    sequence: str = DEFAULT_SEQUENCE,
    config: str = DEFAULT_MRQ_CONFIG,
    frames: str = DEFAULT_FRAMES,
    chunk_size: int = DEFAULT_CHUNK_SIZE,
    engine_version: Optional[str] = None,
    encode_video: bool = False,
    video_fps: Optional[int] = None,
    video_crf: Optional[int] = None,
    target_hosts: Optional[Sequence[str]] = None,
    input_files: Optional[Iterable[tuple[str, str]]] = None,
) -> dict:
    """
    Submit an Unreal Engine 5 Movie Render Queue job to hosting-gpu.

    Args:
        coordinator_url: Base URL of the hosting-gpu coordinator.
        job_name: Display name in the dashboard (defaults to sequence + project name).
        project_file: Path to the .uproject file (auto-detected in UE5 Editor if omitted).
        map_path: Unreal package path of the map, e.g. '/Game/Maps/MainLevel'.
        sequence: Unreal package path of the Level Sequence asset.
        config: Unreal package path of the MoviePipelineMasterConfig asset.
        frames: Frame list string, e.g. '1-120' or '1,10-40'.
        chunk_size: Frames per distributed task.
        engine_version: Optional UE5 version filter prefix, e.g. '5.5'. Auto-detected if omitted.
        encode_video: Assemble finished frames into output.mp4 on completion via ffmpeg.
        video_fps: Optional MP4 framerate (1-240). Defaults to 24 on coordinator when omitted.
        video_crf: Optional H.264 CRF quality (0 lossless - 51 worst). Defaults to 18 when omitted.
        target_hosts: Optional list of host UUIDs to restrict scheduling to.
        input_files: Optional iterable of (local_path, rel_path) pairs to upload alongside the job.

    Returns:
        The created Job JSON object from POST /api/jobs.
    """
    base_url = coordinator_url.strip().rstrip("/")
    if not base_url:
        raise ValueError("coordinator_url cannot be empty.")

    resolved_project = (project_file or _detect_project_file()).strip()
    resolved_map = (map_path or _detect_current_map()).strip()
    resolved_version = engine_version if engine_version is not None else _detect_engine_version()

    if not sequence.strip():
        raise ValueError("sequence path cannot be empty.")
    if not config.strip():
        raise ValueError("config path cannot be empty.")
    if chunk_size < 1:
        raise ValueError("chunk_size must be at least 1.")
    if video_fps is not None and not (1 <= int(video_fps) <= 240):
        raise ValueError("video_fps must be between 1 and 240.")
    if video_crf is not None and not (0 <= int(video_crf) <= 51):
        raise ValueError("video_crf must be between 0 and 51.")

    resolved_name = (job_name or "").strip()
    if not resolved_name:
        seq_leaf = sequence.strip().rstrip("/").split("/")[-1]
        proj_leaf = os.path.splitext(os.path.basename(resolved_project))[0]
        resolved_name = f"{proj_leaf} - {seq_leaf}" if proj_leaf else seq_leaf

    inputs = _upload_inputs(base_url, input_files) if input_files else []

    payload = {
        "name": resolved_name,
        "spec": {
            "engine": "unreal",
            "project_file": resolved_project,
            "map": resolved_map,
            "sequence": sequence.strip(),
            "config": config.strip(),
            "engine_version": resolved_version.strip() if resolved_version else None,
            "frames": frames.strip(),
            "chunk_size": int(chunk_size),
            "encode_video": bool(encode_video),
            "video_fps": int(video_fps) if (encode_video and video_fps is not None) else None,
            "video_crf": int(video_crf) if (encode_video and video_crf is not None) else None,
        },
        "inputs": inputs,
        "target_hosts": list(target_hosts) if target_hosts else [],
    }

    job = _http_json(f"{base_url}/api/jobs", "POST", payload)
    job_id = job.get("id", "")
    job_url = f"{base_url}/jobs/{job_id}" if job_id else f"{base_url}/jobs"
    _log(f"Submitted UE5 MRQ job '{resolved_name}' -> {job_id} ({job_url})")
    return job


if __name__ == "__main__":
    try:
        submit_mrq_job()
    except Exception as exc:
        _log_error(str(exc))
        raise
