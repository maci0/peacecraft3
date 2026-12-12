#!/usr/bin/env python3
"""Simulation CPU workloads: user-mode instruction counts (perf stat), allocation counters and
output digests. Elapsed time and instruction counts are report-only. Real-asset modes need
PCX_SIM_BENCH_INSTALL and PCX_SIM_BENCH_MAP (the local install and the extracted Human03 map).

--check compares the deterministic counters (allocation calls, reallocations, requested bytes,
fixed-work counters) and the output digest of every run against tools/perf/budgets/sim.json and
exits 1 when a counter exceeds its budget, a digest differs, or a budget was raised above the
committed one. Budgets only go down."""
import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]
MANIFEST = ROOT / 'tools/perf/sim_bench/Cargo.toml'
TARGET = ROOT / '.scratch/perf-sim/target'
RESULTS = ROOT / '.scratch/perf-sim/results'
BUDGETS = ROOT / 'tools/perf/budgets/sim.json'
SYNTHETIC = ['script-vm baseline', 'script-vm run']
ASSETS = ['script-front-end load', 'script-front-end parse', 'script-front-end resolve', 'human03 0', 'human03 4096']
# Reported fields that are counters of fixed work. Each must not exceed its budget.
COUNTERS = ('allocations', 'reallocations', 'allocated_bytes', 'vision_cell_visits')
INSTALL_EXE = 'Warcraft III.exe'
# The workload name each mode prefix runs. Pairing is exact: a substring
# match lets a name like 'sim-script-vm-v1-x' skip the variant checks
# below, which branch on the exact name.
WORKLOADS = {
    'script-vm': 'sim-script-vm-v1',
    'script-front-end': 'sim-script-front-end-v1',
    'human03': 'sim-human03-v1',
}


def is_count(value) -> bool:
    """A decidable count: finite and non-negative, never bool/str/NaN.

    NaN passes every budget test (all NaN comparisons are false), a
    negative count reads as a saving, and a string crashes the gate:
    none decides a verdict, so each refuses the run.
    """
    if isinstance(value, bool):
        return False
    if isinstance(value, int):
        return value >= 0
    # A fractional value is not a count of anything; only an integral
    # float (a JSON '6.0') reads as the count it names.
    return isinstance(value, float) and math.isfinite(value) and value >= 0 and value.is_integer()


def instruction_count(stat_csv: str) -> int:
    """Parse the `instructions:u` count from `perf stat -x,` output.

    Refuses a missing, refused (`<not counted>`/`<not supported>`) or zero count
    and a multiplexed count (running time below enabled time, shown in the
    percent-running column): each reads like a fast result while deciding
    nothing. A zero window is an error, never a pass.
    """
    lines = [
        line for line in stat_csv.splitlines()
        if not line.startswith('#')
        and len(line.split(',')) > 2
        and line.split(',')[2].startswith('instructions:u')
    ]
    if len(lines) > 1:
        raise RuntimeError(f'perf output has more than one instructions:u line: {stat_csv!r}')
    for line in lines:
        fields = line.split(',')
        if not fields[0].isdigit():
            raise RuntimeError(f'perf did not count instructions: {line!r}')
        count = int(fields[0])
        # Column 4 is percent of time running; <100 means the counter was
        # multiplexed and its count is scaled, not a measurement. A
        # missing or unparsable column decides nothing either: never
        # read it as 100% running.
        if len(fields) <= 4:
            raise RuntimeError(f'perf output has no percent-running column: {line!r}')
        if fields[4].strip() not in ('100.00', '100.00%'):
            try:
                running = float(fields[4].strip().rstrip('%'))
            except ValueError:
                raise RuntimeError(f'perf percent-running is unparsable, count decides nothing: {line!r}') from None
            # float('nan') < 100 is False and >100 always true, so a
            # nan/inf column would pass the <100 test below as if it
            # read 100% running. Only a finite value decides.
            if not math.isfinite(running):
                raise RuntimeError(f'perf percent-running is not finite, count decides nothing: {line!r}')
            # Percent-running cannot exceed 100, so >100 is as malformed
            # as <100 (multiplexed or scaled): neither decides anything.
            if running != 100.0:
                raise RuntimeError(
                    f'perf instruction counter was multiplexed ({fields[4].strip()}% running), '
                    f'count {count} decides nothing: {line!r}'
                )
        if count == 0:
            raise RuntimeError(f'perf counted zero instructions (window collected no work): {line!r}')
        return count
    raise RuntimeError(f'no instructions:u line in perf output: {stat_csv!r}')


def host_target_level() -> dict | None:
    """The shipped/host instruction-set level this build was measured at.

    This runner sets no -C target-cpu, so the level is rustc's host
    default for the host target (see run.py). Named on every report so a
    count measured with host-default lanes never reads as a generic-level
    or shipped-level count.
    """
    try:
        machine = {'x86_64': 'x86_64-unknown-linux-gnu', 'aarch64': 'aarch64-unknown-linux-gnu'}.get(
            subprocess.run(['uname', '-m'], capture_output=True, text=True, check=False, timeout=10).stdout.strip()
        )
    except (OSError, subprocess.TimeoutExpired):
        return None
    if machine is None or sys.platform != 'linux':
        return None
    try:
        cfg = subprocess.run(['rustc', '--print', 'cfg', '--target', machine],
                             capture_output=True, text=True, check=False, timeout=30).stdout
    except (OSError, subprocess.TimeoutExpired):
        return None
    features = sorted(
        line.split('=', 1)[1].strip('"')
        for line in cfg.splitlines()
        if line.startswith('target_feature=')
    )
    return {
        'target': machine,
        'target_cpu': '(rustc host default; no -C target-cpu set by this runner)',
        'features': features,
    }


def paired_refusal(mode: str, report: dict, *, require_variant: bool = True) -> str | None:
    """Why `report` cannot be judged as `mode`, or None when it can.

    Pairing is by exact workload name (WORKLOADS, or the mode's own bare
    name for an unlisted prefix): a substring match lets a name like
    'sim-script-vm-v1-x' carry a mode's budget while skipping the variant
    checks, which branch on the exact name. The bare name alone cannot
    tell variants apart (human03 0 vs 4096, script-vm baseline vs run),
    so the params the report carries must match the mode's arguments.

    At measure time (instructions()) require_variant=False: a missing
    variant discriminator refuses nothing there -- check() refuses it
    where a verdict needs it -- but a discriminator that is present and
    mismatches, like a wrong workload name, still refuses everywhere.
    """
    name = report.get('workload')
    bare = mode.split()[0]
    if name is None:
        return f'mode {mode!r} paired with a report naming no workload: refusing a mispaired run'
    if name != WORKLOADS.get(bare, bare):
        return f'mode {mode!r} paired with report for workload {name!r}: refusing a mispaired run'
    if name == 'sim-human03-v1':
        ticks = mode.split()[1] if len(mode.split()) > 1 else None
        if ticks is not None and require_variant and 'ticks' not in report:
            return f'mode {mode!r} paired with a human03 report naming no ticks: refusing a mispaired run'
        # Exact int only, as for tick_reached below: True == 1 and
        # 4096.0 == 4096 in Python, so an equality-only check pairs a
        # bool/float discriminator with the ticked budget.
        if ticks is not None and 'ticks' in report and (type(report.get('ticks')) is not int or report.get('ticks') != int(ticks)):
            return f'mode {mode!r} paired with human03 report for ticks {report.get("ticks")!r}: refusing a mispaired run'
        if ticks is not None and require_variant and 'tick_reached' not in report:
            return f'mode {mode!r} paired with a human03 report naming no tick_reached: refusing a mispaired run'
        # The requested ticks are what the mode asked for; tick_reached is
        # what the clock actually stepped. A report claiming the ticks
        # while the clock never moved did not run the ticked work, and
        # its counters would be judged as a ticked run's savings.
        if ticks is not None and 'tick_reached' in report and (type(report.get('tick_reached')) is not int or report['tick_reached'] != int(ticks)):
            return f'mode {mode!r} paired with human03 report reaching tick {report.get("tick_reached")!r} for {ticks} ticks: refusing a mispaired run'
        # Each tick samples vision, so a ticked run with zero cell visits
        # never reached the sampled work (or sampled nothing): only a
        # zero-tick run may report zero visits.
        if ticks is not None and int(ticks) > 0 and report.get('vision_cell_visits') == 0:
            return f'mode {mode!r} paired with human03 report for {ticks} ticks but vision_cell_visits is zero: the ticked work was not sampled; refusing a mispaired run'
    elif name == 'sim-script-vm-v1':
        expected = mode.split()[1] if len(mode.split()) > 1 else None
        if expected is not None and require_variant and 'executed' not in report:
            return f'mode {mode!r} paired with a script-vm report naming no executed flag: refusing a mispaired run'
        # Exact bool only: 1 == True in Python, so an equality-only check
        # pairs an integer flag with the run variant's budget.
        if expected is not None and 'executed' in report and (type(report.get('executed')) is not bool or report.get('executed') != ('run' == expected)):
            return f'mode {mode!r} paired with script-vm report executed={report.get("executed")!r}: refusing a mispaired run'
    elif name == 'sim-script-front-end-v1':
        expected = mode.split()[1] if len(mode.split()) > 1 else None
        if expected is not None and require_variant and 'stage' not in report:
            return f'mode {mode!r} paired with a script-front-end report naming no stage: refusing a mispaired run'
        if expected is not None and 'stage' in report and report.get('stage') != expected:
            return f'mode {mode!r} paired with script-front-end report stage={report.get("stage")!r}: refusing a mispaired run'
    return None


def instructions(binary: Path, mode: str) -> dict:
    stat = RESULTS / 'stat.txt'
    # A prior run's stat under this shared name would be read as this
    # run's count if perf exits 0 without writing: refuse it whole, as
    # assets.py does (mirrored in its StaleStatTests).
    stat.unlink(missing_ok=True)
    run = subprocess.run(['perf', 'stat', '-e', 'instructions:u', '-x,', '-o', str(stat), str(binary), *mode.split()],
                         cwd=ROOT, check=True, text=True, capture_output=True, timeout=600)
    report = json.loads(run.stdout)
    if not stat.exists():
        raise RuntimeError(f'{mode}: perf wrote no stat file; refusing a run that counted nothing')
    report['instructions_user'] = instruction_count(stat.read_text())
    # A report for another workload must not be written down with this
    # mode's count, as assets.py refuses in run_once: sim.json is read as
    # verdicts even without --check.
    refusal = paired_refusal(mode, report, require_variant=False)
    if refusal is not None:
        raise RuntimeError(refusal)
    report['host_target_level'] = host_target_level()
    report['profile'] = 'release-o3-thin-lto'
    return report


def sha256_of(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open('rb') as handle:
        for block in iter(lambda: handle.read(1 << 20), b''):
            digest.update(block)
    return digest.hexdigest()


def input_identities() -> dict:
    """Hashes of the local inputs the real-asset budgets were measured on."""
    exe = Path(os.environ['PCX_SIM_BENCH_INSTALL']) / INSTALL_EXE
    return {'install_exe_sha256': sha256_of(exe), 'map_sha256': sha256_of(Path(os.environ['PCX_SIM_BENCH_MAP']))}


def committed_budgets() -> dict | None:
    """The budget file at HEAD, or None when it is not tracked yet."""
    # No in-process git API exists; the committed copy is the only reference a raise can be judged by.
    shown = subprocess.run(['git', 'show', f'HEAD:{BUDGETS.relative_to(ROOT)}'], cwd=ROOT, text=True, capture_output=True)
    return json.loads(shown.stdout) if shown.returncode == 0 else None


def check(reports: list[dict], modes: list[str], with_assets: bool) -> list[str]:
    """Failures of `reports` (one per mode, in order) against the budget file."""
    budgets = json.loads(BUDGETS.read_text())
    # Refuse a short or mispaired run whole: fewer results than modes, or a
    # report naming a different workload than its mode, decides nothing.
    # Pairing by position alone would let a missing mode pass silently.
    if len(reports) != len(modes):
        return [f'results {len(reports)} != modes {len(modes)}: refusing a short run; refusing the run']
    if not modes:
        return ['no modes measured; refusing the run']
    paired = []
    for mode, report in zip(modes, reports):
        # A report naming another workload, or another variant of this
        # one, decides nothing about which mode ran: pairing by position
        # alone would let it pass under this mode's budget.
        refusal = paired_refusal(mode, report)
        if refusal is not None:
            return [refusal]
        paired.append((mode, report))
    failures: list[str] = []
    if len(reports) != len(modes):
        failures.append(f'{len(reports)} reports for {len(modes)} modes; refusing the run')
        return failures
    if with_assets:
        # A budget file without its input identities decides nothing for
        # real-asset modes: refuse instead of KeyError or a silent skip.
        budget_inputs = budgets.get('inputs')
        if not isinstance(budget_inputs, dict):
            return [f'budget {BUDGETS}: no inputs identities; refusing the run']
        measured = input_identities()
        for name, value in measured.items():
            if budget_inputs.get(name) != value:
                failures.append(f'input {name} is {value}, the budgets were measured on {budget_inputs.get(name)}')
    # A budget file with no workloads table decides nothing for any mode:
    # refuse whole instead of KeyError.
    if not isinstance(budgets.get('workloads'), dict):
        return [f'budget {BUDGETS}: no workloads table; refusing the run']
    if with_assets:
        # A full run that dropped a budgeted mode passes vacuously for
        # it: fewer cases than budgeted decides nothing for the missing
        # ones. A subset run (--no-assets) is exempt by design.
        for name in sorted(set(budgets['workloads']) - set(modes)):
            failures.append(f'{name}: budgeted but not measured; refusing the run')
    # Every budgeted counter zero means the work never ran; it would
    # pass every bound while gating nothing.
    zero_modes = []
    for mode, report in paired:
        budget = budgets['workloads'].get(mode)
        if isinstance(budget, dict) and budget and any(c in budget for c in COUNTERS) and all(
            c in report and is_count(report[c]) and report[c] == 0
            for c in COUNTERS if c in budget
        ):
            zero_modes.append(mode)
    for mode in zero_modes:
        failures.append(f'{mode}: every counter is zero; the run did no counted work; refusing the run')
    for mode, report in paired:
        budget = budgets['workloads'].get(mode)
        if budget is None:
            failures.append(f'{mode}: no budget')
            continue
        if not isinstance(budget, dict):
            failures.append(f'{mode}: budget is not a table; refusing the run')
            continue
        # Fields the verdict reads must be present and reported by name:
        # a missing digest or a counter the budget file stopped governing
        # decides nothing, and a KeyError crash is not a refusal.
        if 'digest' not in report or 'digest' not in budget:
            failures.append(f'{mode}: digest not reported or not budgeted; refusing the run')
        elif budget['digest'] != report['digest']:
            failures.append(f'{mode}: digest {report["digest"]} differs from {budget["digest"]} (behaviour changed)')
        for counter in COUNTERS:
            # A budget covering a counter the report lacks decides nothing for
            # that counter: the work may not have run. Refuse, never skip.
            # Symmetrically, a reported counter with no budget is ungated:
            # deleting its budget line must not pass the regression.
            if counter not in report:
                if counter in budget:
                    failures.append(f'{mode}: {counter} not reported; budgeted but not reported (work may not have run); refusing the run')
                continue
            if counter not in budget:
                failures.append(f'{mode}: {counter} {report[counter]} reported but has no budget; ungated, refusing the run')
            elif not is_count(report[counter]):
                failures.append(f'{mode}: {counter} {report[counter]!r} is not a count; refusing the run')
            elif not is_count(budget[counter]):
                failures.append(f'{mode}: {counter} budget {budget[counter]!r} is not a count; refusing the run')
            elif report[counter] > budget[counter]:
                failures.append(f'{mode}: {counter} {report[counter]} exceeds the budget {budget[counter]}')
            else:
                print(f'{mode}: {counter} {report[counter]} within the budget {budget[counter]}')
    previous = committed_budgets()
    if previous is None:
        # No committed budget to judge a raise by. The budget file is tracked
        # in this repository, so its absence at HEAD means git could not be
        # read, not a first run: refuse rather than pass a raise unchecked.
        failures.append('no committed budgets at HEAD; budgets-only-go-down not checked, refusing the run')
    if previous is not None:
        committed_workloads = previous.get('workloads') if isinstance(previous, dict) else None
        if not isinstance(committed_workloads, dict):
            failures.append('committed budgets have no workloads table; refusing the run')
            return failures
        for mode, old in committed_workloads.items():
            if not isinstance(old, dict):
                failures.append(f'{mode}: committed budget is not a table; refusing the run')
                continue
            for counter in COUNTERS:
                new_entry = budgets['workloads'].get(mode)
                new = new_entry.get(counter) if isinstance(new_entry, dict) else None
                # A non-count budget (NaN included) never exceeds the
                # committed one under `>`, so a raised-to-NaN budget
                # would pass budgets-only-go-down while gating nothing.
                if counter in old and not is_count(old[counter]):
                    failures.append(f'{mode}: {counter} committed budget {old[counter]!r} is not a count; refusing the run')
                elif counter in old and (new is None or not is_count(new) or new > old[counter]):
                    failures.append(f'{mode}: {counter} budget {new} is above the committed {old[counter]}; budgets only go down')
    return failures


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--no-assets', action='store_true', help='run only the synthetic script VM workload')
    parser.add_argument('--check', action='store_true', help='fail when a counter exceeds tools/perf/budgets/sim.json')
    args = parser.parse_args()
    RESULTS.mkdir(parents=True, exist_ok=True)
    # Unlink before the build: a failed build must not leave last run's
    # sim.json readable as this run's verdict.
    (RESULTS / 'sim.json').unlink(missing_ok=True)
    subprocess.run(['cargo', 'build', '--locked', '--release', '--manifest-path', str(MANIFEST), '--target-dir', str(TARGET)],
                   cwd=ROOT, check=True)
    binary = TARGET / 'release/peacecraft-sim-bench'
    modes = SYNTHETIC + ([] if args.no_assets else ASSETS)
    if not args.no_assets:
        missing = [name for name in ('PCX_SIM_BENCH_INSTALL', 'PCX_SIM_BENCH_MAP') if name not in os.environ]
        if missing:
            raise SystemExit(f'set {", ".join(missing)} or pass --no-assets')
    reports = [instructions(binary, mode) for mode in modes]
    (RESULTS / 'sim.json').write_text(json.dumps(reports, indent=2) + '\n')
    for report in reports:
        print(json.dumps(report, sort_keys=True))
    if args.check:
        failures = check(reports, modes, not args.no_assets)
        for failure in failures:
            print(f'FAIL {failure}', file=sys.stderr)
        raise SystemExit(1 if failures else 0)


if __name__ == '__main__':
    main()
