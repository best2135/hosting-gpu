"""Run an isolated coordinator and exercise a real agent executable replacement."""
import hashlib, pathlib, shutil, socket, subprocess, tempfile, time
root = pathlib.Path(__file__).resolve().parents[1]
with tempfile.TemporaryDirectory(prefix='hosting-gpu-update-') as tmp:
    d = pathlib.Path(tmp)
    sock = socket.socket(); sock.bind(('127.0.0.1', 0)); port = sock.getsockname()[1]; sock.close()
    exe = d / 'hosting-gpu-agent'
    shutil.copy2(root / 'target/debug/hosting-gpu-agent', exe)
    dist = d / 'dist/x86_64-unknown-linux-gnu'; dist.mkdir(parents=True)
    published = dist / exe.name
    shutil.copy2(exe, published)
    with published.open('ab') as f: f.write(b'update-e2e-build')
    wanted = hashlib.sha256(published.read_bytes()).hexdigest()
    with (d / 'coordinator.log').open('w') as clog, (d / 'agent.log').open('w') as alog:
        coordinator = subprocess.Popen([str(root / 'target/debug/coordinator'), '--listen', f'127.0.0.1:{port}', '--dev-user', 'test', '--db', str(d / 'db'), '--data-dir', str(d / 'data'), '--agent-dir', str(d / 'dist')], stdout=clog, stderr=clog)
        agent = subprocess.Popen([str(exe), '--state-dir', str(d / 'state'), '--cache-dir', str(d / 'cache'), 'run', '--coordinator', f'ws://127.0.0.1:{port}/api/agent'], stdout=alog, stderr=alog)
        try:
            deadline = time.monotonic() + 70
            while time.monotonic() < deadline:
                log = (d / 'agent.log').read_text()
                if 'new agent build confirmed' in log:
                    assert hashlib.sha256(exe.read_bytes()).hexdigest() == wanted
                    assert not pathlib.Path(str(exe) + '.old').exists()
                    print('PASS real agent swapped, re-execed, reconnected and confirmed')
                    # A startup failure must be rejected before replacing the working agent.
                    broken = published.with_suffix('.tmp')
                    broken.write_bytes(b"#!/bin/sh\nexit 101\n")
                    broken.chmod(0o755)
                    broken.replace(published)
                    failure_deadline = time.monotonic() + 20
                    while time.monotonic() < failure_deadline:
                        if 'does not run' in (d / 'agent.log').read_text() or 'not updating the agent' in (d / 'agent.log').read_text():
                            assert hashlib.sha256(exe.read_bytes()).hexdigest() == wanted
                            print('PASS broken build rejected; working agent retained')
                            break
                        time.sleep(.5)
                    else:
                        raise AssertionError('broken build was not checked')
                    break
                time.sleep(.5)
            else:
                raise AssertionError((d / 'agent.log').read_text() + (d / 'coordinator.log').read_text())
        finally:
            agent.terminate(); coordinator.terminate()
            agent.wait(timeout=10); coordinator.wait(timeout=10)
