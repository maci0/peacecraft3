#!/usr/bin/env python3
"""Allocation regression gate; optional timing and Callgrind counts are reports."""
import argparse
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess

ROOT = Path(__file__).resolve().parents[2]
TARGET = ROOT / '.scratch/perf/target'
RESULTS = ROOT / '.scratch/perf/results'


def disable_core_dump():
    import resource
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))


def command(arguments, profiling=False):
    options = {'preexec_fn': disable_core_dump} if profiling and os.name == 'posix' else {}
    return subprocess.run(arguments, cwd=ROOT, check=True, text=True, capture_output=True, **options).stdout.strip()


def instruction_count(path):
    events = summary = None
    for line in path.read_text().splitlines():
        if line.startswith('events:'):
            # Callgrind writes one events and one summary line. A second
            # of either is a malformed or mixed file, and last-wins reads
            # an arbitrary count from it.
            if events is not None:
                raise RuntimeError('Callgrind file has more than one events line; refusing it')
            events = line.split()[1:]
        if line.startswith('summary:'):
            if summary is not None:
                raise RuntimeError('Callgrind file has more than one summary line; refusing it')
            try:
                summary = [int(value) for value in line.split()[1:]]
            except ValueError:
                raise RuntimeError('Callgrind summary is not a count; refusing it') from None
    if events is None or summary is None or 'Ir' not in events:
        raise RuntimeError('Callgrind did not report instruction counts')
    index = events.index('Ir')
    if index >= len(summary):
        raise RuntimeError('Callgrind summary does not cover the Ir event; refusing a short count')
    count = summary[index]
    if count < 0:
        raise RuntimeError(f'Callgrind summary count {count} is negative; refusing it')
    if count == 0:
        raise RuntimeError('No workload instructions collected; check the pcx_perf_measure symbol')
    return count


def host_target_level():
    """Instruction-set level of this host's default rustc target.

    A perf binary built without an explicit `--target`/`target-cpu` inherits
    the host default above, so its counts describe that level, not a shipped
    desktop level. Naming it keeps a native gain from being read as a
    shipped-level gain. Returns None where rustc cannot be queried, and the
    sorted `target_feature` set for the host target where it can.
    """
    try:
        cfg = subprocess.run(
            ['rustc', '--print', 'cfg'],
            check=True, capture_output=True, text=True, timeout=30,
        ).stdout
    except (OSError, subprocess.SubprocessError):
        return None
    target_arch = None
    target_os = None
    features = []
    for line in cfg.splitlines():
        if line.startswith('target_arch='):
            target_arch = line.split('=', 1)[1].strip('"')
        elif line.startswith('target_os='):
            target_os = line.split('=', 1)[1].strip('"')
        elif line.startswith('target_feature='):
            features.append(line.split('=', 1)[1].strip('"'))
    if target_arch is None:
        return None
    return {
        'target': f'{target_arch}-{target_os}' if target_os else target_arch,
        'target_features': sorted(features),
        'target_cpu': '(rustc host default; no -C target-cpu set by this runner)',
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument('--timing', action='store_true', help='report elapsed time; never use it as a speed gate')
    mode.add_argument('--instructions', action='store_true', help='report scoped Callgrind instruction counts')
    args = parser.parse_args()
    RESULTS.mkdir(parents=True, exist_ok=True)
    # Unlink before the build: a failed build must not leave last run's
    # verdict readable as this run's (assets.py command_run does the same).
    result_path = RESULTS / ('instructions.json' if args.instructions else 'timing.json' if args.timing else 'gate.json')
    result_path.unlink(missing_ok=True)
    (RESULTS / 'simulation.callgrind').unlink(missing_ok=True)
    command(['cargo', 'build', '--locked', '--manifest-path', 'tools/perf/Cargo.toml', '--release', '--target-dir', str(TARGET)])
    binary = TARGET / 'release' / ('peacecraft-perf.exe' if os.name == 'nt' else 'peacecraft-perf')
    invocation = [str(binary)] + (['--timing'] if args.timing else [])
    valgrind_version = None
    if args.instructions:
        valgrind = shutil.which('valgrind')
        if not valgrind:
            raise RuntimeError('Valgrind is not installed; the allocation gate does not require it')
        valgrind_version = command([valgrind, '--version'])
        profile = RESULTS / 'simulation.callgrind'
        profile.unlink(missing_ok=True)
        invocation = [valgrind, '--tool=callgrind', '--collect-atstart=no', '--toggle-collect=*pcx_perf_measure*', f'--callgrind-out-file={profile}', *invocation]
    report = json.loads(command(invocation, profiling=args.instructions))
    report.update({'target_arch': platform.machine(), 'os': platform.system(), 'compiler': command(['rustc', '--version']), 'profile': 'release-opt3-cgu1-lto-off', 'rustflags': os.environ.get('RUSTFLAGS', ''), 'host_target_level': host_target_level(), 'valgrind': valgrind_version})
    if args.instructions:
        report['instructions_report_only'] = instruction_count(profile)
    result_path.write_text(json.dumps(report, indent=2) + '\n')
    print(json.dumps(report, sort_keys=True))


if __name__ == '__main__':
    try:
        main()
    except subprocess.CalledProcessError as error:
        print(error.stdout or '', end='')
        print(error.stderr or '', end='')
        raise SystemExit(error.returncode)
    except (OSError, ValueError, RuntimeError) as error:
        raise SystemExit(str(error))
