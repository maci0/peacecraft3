#!/usr/bin/env python3
"""Lowers tools/perf/budgets/render.json from observed render-cpu runs; never raises a limit.

Each run of the ignored fixture `mounted_campaign_render_cpu_workload` writes
`render-budget-observed.json` next to its summary. This tool merges several of them:

    python3 tools/perf/render_budget.py OBSERVED.json [OBSERVED.json ...] [--write]

The new limit of a counter is its largest observed value, raised by a headroom for the
counters that repeat only approximately: ALLOCATOR_HEADROOM_PERCENT for allocator calls and
bytes, MENU_HEADROOM_PERCENT for every counter of the menu phase. A counter whose new limit would exceed
the limit already in the file is an error: raise nothing, find the regression. Without
`--write` the result is printed and the file is left alone. The enforcing check is the fixture
itself (`PCX_RENDER_BUDGET=tools/perf/budgets/render.json`).
"""
import argparse
import json
import math
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
BUDGET = ROOT / 'tools/perf/budgets/render.json'
VERSION = 1
# Allocator totals include background threads (spread under 0.1% between identical runs). The
# menu animation phase at capture depends on asset-load timing (spread up to about 2%).
ALLOCATOR_HEADROOM_PERCENT = 1
MENU_HEADROOM_PERCENT = 5
ALLOCATOR_SUFFIXES = ('.allocation_calls', '.requested_bytes')
MENU_PREFIX = 'menu.'


def headroom_percent(name):
    if name.startswith(MENU_PREFIX):
        return MENU_HEADROOM_PERCENT
    return ALLOCATOR_HEADROOM_PERCENT if name.endswith(ALLOCATOR_SUFFIXES) else 0


def load(path):
    data = json.loads(Path(path).read_text())
    if data.get('version') != VERSION:
        raise SystemExit(f'{path}: version {data.get("version")} is not {VERSION}')
    # A document without the fields the verdict reads decides nothing:
    # refuse it by name instead of KeyError or a silently empty limit set.
    if not isinstance(data.get('workload'), str) or not isinstance(data.get('limits'), dict) or not data['limits']:
        raise SystemExit(f'{path}: missing workload or limits; refusing the run')
    return data


def merged(runs):
    workloads = {run['workload'] for run in runs}
    if len(workloads) != 1:
        raise SystemExit(f'runs disagree on the workload: {sorted(workloads)}')
    names = [set(run['limits']) for run in runs]
    if any(found != names[0] for found in names):
        raise SystemExit('runs disagree on the counter set')
    limits = {}
    for name in sorted(names[0]):
        # Validate every observation, not only the max: max() drops a NaN
        # in second place, so [100, NaN] merged to 100 and the NaN run
        # vanished from the verdict.
        for run in runs:
            value = run['limits'][name]
            if isinstance(value, bool) or not isinstance(value, (int, float)) or not math.isfinite(value) or value < 0:
                raise SystemExit(f'counter {name} observed {value!r}; refusing a run that did no counted work')
        highest = max(run['limits'][name] for run in runs)
        limits[name] = math.ceil(highest * (100 + headroom_percent(name)) / 100)
    # A single zero counter is a legitimately idle counter (the committed
    # budget holds zero limits), and its limit stays zero after headroom,
    # so it still fails on any work. Only a run where every counter is
    # zero did no counted work at all.
    if any(all(value == 0 for value in run['limits'].values()) for run in runs):
        raise SystemExit('a run did no counted work; refusing to lower')
    return workloads.pop(), limits


def main():
    parser = argparse.ArgumentParser(description=__doc__.split('\n\n')[0])
    parser.add_argument('observed', nargs='+', help='render-budget-observed.json files')
    parser.add_argument('--budget', default=str(BUDGET))
    parser.add_argument('--write', action='store_true', help='replace the budget file')
    args = parser.parse_args()
    workload, limits = merged([load(path) for path in args.observed])
    path = Path(args.budget)
    if path.exists():
        current = load(path)
        if current['workload'] != workload:
            raise SystemExit(f'budget workload {current["workload"]} is not {workload}')
        dropped = sorted(set(current['limits']) - set(limits))
        if dropped:
            for name in dropped:
                print(f'{name}: budgeted but not observed; refusing to drop it', file=sys.stderr)
            return 1
        # A counter the budget file does not have yet has no committed bound
        # to lower: adding one needs a new workload version (see render-cpu.md).
        # Writing it in silently would mint a passing limit from one run.
        added = sorted(set(limits) - set(current['limits']))
        if added:
            for name in added:
                print(f'{name}: observed but not budgeted; refusing to add it without a new workload version', file=sys.stderr)
            return 1
        # A non-count committed limit (NaN, string) decides nothing:
        # comparison against NaN is false, so every merged limit would
        # read as a lowering and be written over it.
        undecidable = [n for n, cur in current['limits'].items()
                       if isinstance(cur, bool) or not isinstance(cur, (int, float))
                       or not math.isfinite(cur) or cur < 0]
        if undecidable:
            for name in sorted(undecidable):
                print(f'{name}: budget limit {current["limits"][name]!r} is not a count; refusing', file=sys.stderr)
            return 1
        raised = {n: (current['limits'][n], v) for n, v in limits.items()
                  if n in current['limits'] and v > current['limits'][n]}
        for name, (old, new) in raised.items():
            print(f'{name}: {new} would raise the limit {old}', file=sys.stderr)
        if raised:
            return 1
    text = json.dumps({'version': VERSION, 'workload': workload, 'limits': limits}, indent=2) + '\n'
    if args.write:
        path.write_text(text)
    else:
        sys.stdout.write(text)
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
