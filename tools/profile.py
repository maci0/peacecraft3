#!/usr/bin/env python3
"""Local profiling commands. Measurements are reports, never performance gates."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[1]
OUTPUT = ROOT / '.scratch/profiles'


def locate(name):
    found = shutil.which(name)
    local = ROOT / '.tools/profiling' / name
    rocm = Path('/opt/rocm/bin') / name
    return found or (str(local) if local.is_file() else None) or (str(rocm) if rocm.is_file() else None)


def probe(command):
    try:
        result = subprocess.run(command, capture_output=True, text=True, timeout=15)
        return {'available': result.returncode == 0, 'exit_code': result.returncode,
                'output': (result.stdout + result.stderr).strip()[:4000]}
    except (OSError, subprocess.TimeoutExpired) as error:
        return {'available': False, 'error': str(error)}


def new_captures(before, now):
    """RADV captures written since `before`: paths whose mtime changed or that
    are new, with non-zero size. A zero-byte `.rgp` is a file the driver
    created but never filled; it is not a capture."""
    return {path for path, value in now.items()
            if before.get(path) != value and value[1] > 0}


def snapshot_captures(directory):
    captures = {}
    for path in Path(directory).glob('*.rgp'):
        try:
            stat = path.stat()
        except OSError:
            continue  # vanished between glob and stat: no capture to report
        captures[str(path)] = (stat.st_mtime, stat.st_size)
    return captures


def await_captures(before, directory, *, timeout=10.0, interval=0.25,
                   snapshot=snapshot_captures, monotonic=time.monotonic, sleep=time.sleep):
    """Poll until a new capture appears; RADV writes asynchronously, so one
    snapshot at app exit can miss a capture still being written."""
    deadline = monotonic() + timeout
    while monotonic() < deadline:
        found = new_captures(before, snapshot(directory))
        if found:
            return found
        sleep(interval)
    return new_captures(before, snapshot(directory))


def capture_verdict(app_returncode, before, after):
    """Exit code for a gpu run: app failure stays failure; a clean app exit
    with no capture written is also failure, never success."""
    if app_returncode != 0:
        return app_returncode
    return 0 if new_captures(before, after) else 1


def new_rocm_output(before, after):
    """True when rocpd output appeared or changed with non-zero size.

    A clean exit that wrote nothing (or only zero-byte files) under the
    rocm directory is a failed capture, never an empty-but-successful
    trace: an empty trace must not read as an idle GPU."""
    return any(before.get(path) != value and value[1] > 0
               for path, value in after.items())


def snapshot_file(path):
    """(mtime, size) of one capture file, or None when it cannot be stated."""
    try:
        stat = Path(path).stat()
    except OSError:
        return None
    return (stat.st_mtime, stat.st_size)


def new_file_output(before, after):
    """True when one capture file appeared or changed with non-zero size.

    A clean `perf record` exit that left cpu.data untouched would read a
    stale profile from a previous run as this run's; like the rocprof and
    RADV guards, no new non-empty output is a failed capture.
    """
    return after is not None and before != after and after[1] > 0


def snapshot_rocm(directory):
    """Map every file under `directory` to (mtime, size); missing dir is {}."""
    root = Path(directory)
    files = {}
    if not root.exists():
        return files
    for path in root.rglob('*'):
        if not path.is_file():
            continue
        try:
            stat = path.stat()
        except OSError:
            continue
        files[str(path)] = (stat.st_mtime, stat.st_size)
    return files


def doctor():
    tools = {name: locate(name) for name in
             ['perf', 'valgrind', 'rocprofv3', 'rocpd', 'vulkaninfo', 'RadeonGPUProfiler', 'RGP']}
    report = {'tools': tools, 'timing_is_report_only': True}
    if tools['perf']:
        report['perf_self_instructions'] = probe([tools['perf'], 'stat', '-e', 'instructions:u', '--', 'true'])
    if tools['rocprofv3']:
        report['rocprofv3_version'] = probe([tools['rocprofv3'], '--version'])
    if tools['vulkaninfo']:
        # Path only: probing opens the device (a GPU client) on a report command.
        report['vulkaninfo_path'] = tools['vulkaninfo']
    report['gpu_route'] = 'wgpu Vulkan graphics: RADV RGP or Bevy render diagnostics; rocprofv3 is for HIP/HSA workloads'
    print(json.dumps(report, indent=2))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=['doctor', 'cpu', 'gpu', 'rocprof', 'trigger'])
    parser.add_argument('command', nargs=argparse.REMAINDER)
    args = parser.parse_args()
    if args.mode == 'doctor':
        doctor()
        return 0
    OUTPUT.mkdir(parents=True, exist_ok=True)
    if args.mode == 'trigger':
        before = snapshot_captures('/tmp')
        (OUTPUT / 'rgp-trigger').touch()
        # RADV writes asynchronously; a missing file means no capture happened.
        found = await_captures(before, '/tmp')
        if found:
            print(f"RADV capture written: {', '.join(sorted(found))}")
            return 0
        print('no .rgp capture appeared in /tmp within 10s; '
              'is a RADV Vulkan program running under profile.py gpu?', file=sys.stderr)
        return 1
    command = args.command[1:] if args.command[:1] == ['--'] else args.command
    if not command:
        parser.error('provide an application after --')
    environment = os.environ.copy()
    cpu_before = None
    if args.mode == 'cpu':
        tool = locate('perf')
        if not tool:
            parser.error('perf is not installed; use the profile-cpu Bevy trace feature instead')
        cpu_before = snapshot_file(OUTPUT / 'cpu.data')
        command = [tool, 'record', '-e', 'cycles:u', '-F', '199', '--call-graph', 'dwarf',
                   '-o', str(OUTPUT / 'cpu.data'), '--', *command]
    elif args.mode == 'gpu':
        # Mesa RADV's documented graphics capture path; no global driver changes.
        gpu_before = snapshot_captures('/tmp')
        trigger = OUTPUT / 'rgp-trigger'
        trigger.unlink(missing_ok=True)
        environment.update({'WGPU_BACKEND': 'vulkan', 'MESA_VK_TRACE': 'rgp',
                            'MESA_VK_TRACE_TRIGGER': str(trigger)})
        print('Launch uses RADV graphics tracing. Run tools/profile.py trigger at the scene to capture.', flush=True)
    elif args.mode == 'rocprof':
        tool = locate('rocprofv3')
        if not tool:
            parser.error('rocprofv3 is not installed')
        rocprof_before = snapshot_rocm(OUTPUT / 'rocm')
        command = [tool, '--sys-trace', '--output-format', 'rocpd',
                   '--output-directory', str(OUTPUT / 'rocm'), '--', *command]
        print('HIP/HSA compute trace, not a wgpu Vulkan graphics trace.', flush=True)
    returncode = subprocess.run(command, env=environment, cwd=ROOT).returncode
    if args.mode == 'cpu' and returncode == 0:
        if not new_file_output(cpu_before, snapshot_file(OUTPUT / 'cpu.data')):
            print('app exited cleanly but perf wrote no new cpu.data under '
                  f'{OUTPUT / "cpu.data"}; not a successful capture', file=sys.stderr)
            return 1
    if args.mode == 'rocprof' and returncode == 0:
        if not new_rocm_output(rocprof_before, snapshot_rocm(OUTPUT / 'rocm')):
            print('app exited cleanly but rocpd wrote no output under '
                  f'{OUTPUT / "rocm"}; not a successful capture', file=sys.stderr)
            return 1
    if args.mode == 'gpu':
        after = await_captures(gpu_before, '/tmp') if returncode == 0 else snapshot_captures('/tmp')
        verdict = capture_verdict(returncode, gpu_before, after)
        if verdict == 1 and returncode == 0:
            print('app exited cleanly but no capture was written in /tmp; '
                  'not a successful capture', file=sys.stderr)
        return verdict
    return returncode


if __name__ == '__main__':
    try:
        raise SystemExit(main())
    except OSError as error:
        raise SystemExit(str(error))
