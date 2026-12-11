#!/usr/bin/env python3
"""Fixed-work asset loading and decode workloads, measured with perf stat.

The gate metrics are user-mode instructions (`perf stat -e instructions:u`),
allocation calls and requested bytes, plus an output digest that proves decoded
results are unchanged. Wall time is report-only and never decides the exit code.

    python3 tools/perf/assets.py list
    python3 tools/perf/assets.py run [--label before] [--workload NAME]... [--repeat 3]
    python3 tools/perf/assets.py compare BEFORE.json AFTER.json
    python3 tools/perf/assets.py check [--workload NAME]...
    python3 tools/perf/assets.py lower RESULT.json

The install comes from --install or PEACECRAFT3_LEGACY_DIR; assets are read at
run time and never copied. Results go to .scratch/perf-assets/results/.

`check` measures the workloads and fails when an allocation counter exceeds the
versioned budget in tools/perf/budgets/assets.json, or a fixed-work counter or
digest differs. Instruction counts are printed and never decide the exit code.
`lower` rewrites the budget from a result file and only ever lowers it.
"""

from __future__ import annotations

import argparse
import json
import math
import os
import statistics
import subprocess
import sys
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[2]
MANIFEST = ROOT / "tools/perf/assets/Cargo.toml"
BUDGETS = ROOT / "tools/perf/budgets/assets.json"
SCRATCH = ROOT / ".scratch/perf-assets"
TARGET = SCRATCH / "target"
RESULTS = SCRATCH / "results"
BINARY = TARGET / "release/peacecraft-assets-perf"

INSTRUCTION_EVENT = "instructions:u"
# Allowed instruction growth before `compare` calls a change a regression. The
# counts are deterministic for one binary and input, so this only absorbs
# unrelated code-layout shifts from edits elsewhere in the dependency graph.
DEFAULT_TOLERANCE_PERCENT = 2.0
# jpeg-decoder uses rayon; one thread keeps instruction counts independent of scheduling.
DEFAULT_THREADS = 1
BUDGET_VERSION = 1

Report = dict[str, Any]


def build() -> None:
    subprocess.run(
        [
            "cargo",
            "build",
            "--release",
            "--locked",
            "--offline",
            "--manifest-path",
            str(MANIFEST),
            "--target-dir",
            str(TARGET),
        ],
        cwd=ROOT,
        check=True,
    )


def workload_names(binary: Path) -> list[str]:
    listing = subprocess.run(
        [str(binary), "list"], check=True, capture_output=True, text=True, timeout=30
    )
    return [entry["name"] for entry in json.loads(listing.stdout)["workloads"]]


def instructions_from(stat_csv: str) -> int:
    # The run asks perf for exactly one instructions:u count. A second
    # line is a mixed file, and returning the first reads an arbitrary
    # count from it.
    lines = [
        line for line in stat_csv.splitlines()
        if not line.startswith("#")
        and len(line.split(",")) > 2
        and line.split(",")[2].startswith(INSTRUCTION_EVENT)
    ]
    if len(lines) > 1:
        raise RuntimeError(f"perf output has more than one {INSTRUCTION_EVENT} line: {stat_csv!r}")
    for line in lines:
        fields = line.split(",")
        if not fields[0].isdigit():
            raise RuntimeError(f"perf did not count instructions: {line!r}")
        count = int(fields[0])
        # Column 4 is percent of time running; below 100 the counter was
        # multiplexed and its count is scaled, not a measurement. A
        # missing or unparsable column decides nothing either: never
        # read it as 100% running.
        if len(fields) <= 4:
            raise RuntimeError(f"perf output has no percent-running column: {line!r}")
        if fields[4].strip() not in ("100.00", "100.00%"):
            try:
                running = float(fields[4].strip().rstrip("%"))
            except ValueError:
                raise RuntimeError(
                    f"perf percent-running is unparsable, count decides nothing: {line!r}"
                ) from None
            # float('nan') < 100 is False, so a nan/inf column would
            # pass as if it read 100% running. Only a finite value decides.
            if not math.isfinite(running):
                raise RuntimeError(
                    f"perf percent-running is not finite, count decides nothing: {line!r}"
                )
            # Percent-running cannot exceed 100, so >100 is as malformed
            # as <100 (multiplexed or scaled): neither decides anything.
            if running != 100.0:
                raise RuntimeError(
                    f"perf instruction counter was multiplexed ({fields[4].strip()}% running), "
                    f"count {count} decides nothing: {line!r}"
                )
        if count == 0:
            raise RuntimeError(
                f"perf counted zero instructions (window collected no work): {line!r}"
            )
        return count
    raise RuntimeError(f"no {INSTRUCTION_EVENT} line in perf output: {stat_csv!r}")


def run_once(binary: Path, name: str, install: Path, threads: int) -> Report:
    """One process under `perf stat`; the program enables the counter around its window."""
    RESULTS.mkdir(parents=True, exist_ok=True)
    control = SCRATCH / f"control-{os.getpid()}.fifo"
    ack = SCRATCH / f"ack-{os.getpid()}.fifo"
    stat = SCRATCH / f"stat-{os.getpid()}.csv"
    for fifo in (control, ack):
        fifo.unlink(missing_ok=True)
        os.mkfifo(fifo)
    # A stale stat from a prior run under the same pid would be read as
    # this run's count if perf exits 0 without writing: refuse it whole.
    stat.unlink(missing_ok=True)
    try:
        completed = subprocess.run(
            [
                "perf",
                "stat",
                "-x,",
                "-e",
                INSTRUCTION_EVENT,
                "-D",
                "-1",
                "--control",
                f"fifo:{control},{ack}",
                "-o",
                str(stat),
                "--",
                str(binary),
                "run",
                name,
                "--install",
                str(install),
                "--control",
                str(control),
                "--ack",
                str(ack),
                "--timing",
            ],
            cwd=ROOT,
            capture_output=True,
            text=True,
            env={**os.environ, "RAYON_NUM_THREADS": str(threads)},
            timeout=600,
            check=False,
        )
        if completed.returncode != 0:
            raise RuntimeError(
                f"{name} exited {completed.returncode}: {completed.stderr.strip()}"
            )
        report: Report = json.loads(completed.stdout)
        # The binary must name the workload it was asked to run: a report
        # for another workload relabelled as this one (run_workload stamps
        # the requested name) would judge the wrong work against this
        # workload's budget, and two such runs would compare equal while
        # the asked workload never ran.
        if report.get("workload") != name:
            raise RuntimeError(
                f"{name}: binary reported workload {report.get('workload')!r}; refusing a mispaired run"
            )
        if not stat.exists():
            raise RuntimeError(f"{name}: perf wrote no stat file; refusing a run that counted nothing")
        report["instructions_user"] = instructions_from(stat.read_text())
        return report
    finally:
        for path in (control, ack, stat):
            path.unlink(missing_ok=True)


STABLE_FIELDS = (
    "input_digest",
    "output_digest",
    "work",
    "allocations",
    "reallocations",
    "allocated_bytes",
)


def run_workload(
    binary: Path, name: str, install: Path, repeat: int, threads: int
) -> Report:
    if repeat < 1:
        raise RuntimeError(f"{name}: repeat must be at least 1, got {repeat}")
    runs = [run_once(binary, name, install, threads) for _ in range(repeat)]
    for field in STABLE_FIELDS:
        if any(run[field] != runs[0][field] for run in runs):
            raise RuntimeError(
                f"{name}: {field} differs between identical runs: {[r[field] for r in runs]}"
            )
    counts = [run["instructions_user"] for run in runs]
    elapsed = [run["elapsed_ns_report_only"] for run in runs if run["elapsed_ns_report_only"] is not None]
    report = {field: runs[0][field] for field in STABLE_FIELDS}
    # Ceil, never truncate: int(median([10, 11])) == 10 would pass a
    # 10-count budget while one run exceeded it. Rounding up decides
    # the same or stricter than truncating on every input.
    report.update(
        workload=name,
        instructions_user=math.ceil(statistics.median(counts)),
        instructions_user_min=min(counts),
        instructions_user_max=max(counts),
        elapsed_ns_report_only=math.ceil(statistics.median(elapsed)) if elapsed else None,
    )
    return report


def command_list(args: argparse.Namespace) -> int:
    if not args.no_build:
        build()
    print("\n".join(workload_names(BINARY)))
    return 0


def resolve_install(args: argparse.Namespace) -> Path:
    value = args.install or os.environ.get("PEACECRAFT3_LEGACY_DIR")
    if not value:
        raise SystemExit(
            "set --install or PEACECRAFT3_LEGACY_DIR to the Legacy install"
        )
    return Path(value)


def host_target_level() -> dict[str, Any] | None:
    """The host target's generic instruction-set level, or None off-time.

    Mirrors run.py: builds in this tool set no -C target-cpu, so the level
    is rustc's host default for the host target — named here so a result
    file never reads as shipped-level evidence when it is not.
    """
    try:
        machine = {"x86_64": "x86_64-unknown-linux-gnu", "aarch64": "aarch64-unknown-linux-gnu"}.get(
            subprocess.run(["uname", "-m"], capture_output=True, text=True, check=False, timeout=10).stdout.strip()
        )
    except (OSError, subprocess.TimeoutExpired):
        return None
    if machine is None or sys.platform != "linux":
        return None
    try:
        cfg = subprocess.run(
            ["rustc", "--print", "cfg", "--target", machine],
            capture_output=True, text=True, check=False, timeout=30,
        ).stdout
    except (OSError, subprocess.TimeoutExpired):
        return None
    features = sorted(
        line.split("=", 1)[1].strip('"')
        for line in cfg.splitlines()
        if line.startswith("target_feature=")
    )
    return {
        "target": machine,
        "target_cpu": "(rustc host default; no -C target-cpu set by this runner)",
        "features": features,
    }


def toolchain(profile: str = "release-o3-thin-lto") -> dict[str, Any]:
    version = subprocess.run(
        ["rustc", "--version"], check=True, capture_output=True, text=True, timeout=30
    )
    perf = subprocess.run(
        ["perf", "--version"], check=True, capture_output=True, text=True, timeout=30
    )
    return {
        "rustc": version.stdout.strip(),
        "perf": perf.stdout.strip(),
        "profile": profile,
        # RUSTFLAGS changes codegen (opt-level/target-cpu/linker) identically
        # to a profile change; record it so counts from different builds are
        # never compared as one.
        "rustflags": os.environ.get("RUSTFLAGS", ""),
        # The instruction-set level the binary was built for. A native or
        # host-default build counts instructions this machine's wider
        # lanes, not the shipped level's; compare() refuses a mismatch.
        "host_target_level": host_target_level(),
    }


def measure(args: argparse.Namespace, label: str) -> Report:
    """Runs the selected workloads and returns the result document."""
    install = resolve_install(args)
    binary = Path(args.binary) if args.binary else BINARY
    if not (args.no_build or args.binary):
        build()
    names = args.workload or workload_names(binary)
    results = []
    for name in names:
        report = run_workload(binary, name, install, args.repeat, args.threads)
        results.append(report)
        print(
            f"{name:28} instr={report['instructions_user']:>15,} "
            f"spread={report['instructions_user_max'] - report['instructions_user_min']:>9,} "
            f"allocs={report['allocations']:>9,} realloc={report['reallocations']:>7,} "
            f"bytes={report['allocated_bytes']:>12,} digest={report['output_digest']}"
        )
    # An external binary (--binary/--no-build) was not built --release by
    # this runner, so its counts must not be stamped with that profile:
    # compare() keys on `profile`, and a dev binary stamped release would
    # read as a regression or saving against a true release run.
    profile = "external-binary-unverified" if (args.no_build or args.binary) else "release-o3-thin-lto"
    return {
        "label": label,
        "environment": toolchain(profile),
        "repeat": args.repeat,
        "threads": args.threads,
        "results": results,
    }


def command_run(args: argparse.Namespace) -> int:
    path = Path(args.output) if args.output else RESULTS / f"{args.label}.json"
    # A failed run must not leave last run's verdict readable as this run's.
    path.unlink(missing_ok=True)
    document = measure(args, args.label)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(document, indent=2) + "\n")
    print(f"wrote {path}")
    return 0


def budget_entry(report: Report) -> Report:
    return {
        "input_digest": report["input_digest"],
        "output_digest": report["output_digest"],
        "work": report["work"],
        "allocation_calls": report["allocations"] + report["reallocations"],
        "allocated_bytes": report["allocated_bytes"],
    }


def load_budgets() -> Report:
    document: Report = json.loads(BUDGETS.read_text())
    if document.get("version") != BUDGET_VERSION:
        raise RuntimeError(
            f"{BUDGETS}: budget version {document.get('version')!r}, expected {BUDGET_VERSION}"
        )
    return document


BUDGET_FIELDS = ("input_digest", "output_digest", "work", "allocation_calls", "allocated_bytes")


def is_count(value: Any) -> bool:
    """A decidable count: a finite, non-negative number, never bool/str/NaN.

    NaN comparisons are always false, so a NaN counter passes every
    `>` budget check; a negative count passes as a fictitious saving;
    a string crashes the comparison. None of them decides a verdict.
    """
    if isinstance(value, bool):
        return False
    if isinstance(value, int):
        return value >= 0
    # A fractional value is not a count of anything; only an integral
    # float (a JSON '6.0') reads as the count it names.
    return isinstance(value, float) and math.isfinite(value) and value >= 0 and value.is_integer()


def is_work_count(work: Any) -> bool:
    """Fixed-work value is a count or a non-empty table of counts.

    `work` gates by equality, and Python reads True == 1 and NaN != NaN,
    so a bool/NaN work value can pass as the budgeted count. Treat any
    non-count (including a nested one) as deciding nothing.
    """
    if isinstance(work, dict):
        return bool(work) and all(is_count(value) for value in work.values())
    return is_count(work)


def violations(name: str, budget: Report, report: Report) -> list[str]:
    """What a measured workload breaks in its budget; empty when it passes."""
    found = []
    # Every field the verdict reads must exist on both sides: a budget line
    # or report field that vanished decides nothing and must refuse, never
    # crash (KeyError) or pass.
    for field in BUDGET_FIELDS:
        if field not in budget:
            found.append(f"{name}: {field} not in budget; ungated, refusing")
    for field in ("input_digest", "output_digest", "work"):
        if field in budget and field in report and budget[field] != report[field]:
            found.append(f"{name}: {field} {report[field]} != budget {budget[field]}")
        elif field in budget and field not in report:
            found.append(f"{name}: {field} not reported; refusing")
    if "work" in report and not is_work_count(report["work"]):
        found.append(f"{name}: work {report['work']!r} is not a count; refusing")
    if "work" in budget and not is_work_count(budget["work"]):
        found.append(f"{name}: budget work {budget['work']!r} is not a count; refusing")
    for field in ("allocations", "reallocations", "allocated_bytes"):
        if field not in report:
            found.append(f"{name}: {field} not reported; refusing")
        elif not is_count(report[field]):
            found.append(f"{name}: {field} {report[field]!r} is not a count; refusing")
    for field in ("allocation_calls", "allocated_bytes"):
        if field in budget and not is_count(budget[field]):
            found.append(f"{name}: budget {field} {budget[field]!r} is not a count; refusing")
    if is_count(report.get("allocations")) and is_count(report.get("reallocations")):
        calls = report["allocations"] + report["reallocations"]
        if "allocation_calls" in budget and is_count(budget["allocation_calls"]) and calls > budget["allocation_calls"]:
            found.append(
                f"{name}: allocation_calls {calls:,} exceeds budget {budget['allocation_calls']:,}"
            )
    if is_count(report.get("allocated_bytes")) and is_count(budget.get("allocated_bytes")):
        if report["allocated_bytes"] > budget["allocated_bytes"]:
            found.append(
                f"{name}: allocated_bytes {report['allocated_bytes']:,} exceeds budget {budget['allocated_bytes']:,}"
            )
    return found


def command_check(args: argparse.Namespace) -> int:
    budgets = load_budgets()["workloads"]
    document = measure(args, "check")
    failures: list[str] = []
    # Duplicated workloads (e.g. `--workload X --workload X`) must not
    # collapse into one measured entry: fewer distinct results than cases
    # checked decides nothing about the cases that vanished.
    if len(document["results"]) != len({r["workload"] for r in document["results"]}):
        failures.append("duplicate workload in measured results; refusing a short run")
    measured = {report["workload"]: report for report in document["results"]}
    for name, report in measured.items():
        if name not in budgets:
            failures.append(
                f"{name}: no budget; run `lower` on a result file to add it"
            )
        else:
            failures.extend(violations(name, budgets[name], report))
    if not args.workload:
        failures.extend(
            f"{name}: budgeted but not a workload"
            for name in budgets.keys() - measured.keys()
        )
    for failure in failures:
        print(f"FAIL {failure}", file=sys.stderr)
    print(
        "instruction counts are report-only; budgets cover allocations and fixed work"
    )
    return 1 if failures else 0


def command_lower(args: argparse.Namespace) -> int:
    """Lowers budgets to a result file; refuses to raise a counter or change work."""
    document = json.loads(Path(args.result).read_text())
    if not document.get("results"):
        print("FAIL no results to lower from", file=sys.stderr)
        return 1
    budgets: Report = (
        load_budgets()
        if BUDGETS.exists()
        else {"version": BUDGET_VERSION, "workloads": {}}
    )
    refused: list[str] = []
    # Duplicated workloads in one result document decide nothing: the
    # second entry would lower the budget the first just minted in this
    # same run, from two measurements that were never checked against
    # each other (compare/check refuse duplicates whole).
    names = [r.get("workload") for r in document["results"] if isinstance(r, dict)]
    if len(names) != len(set(names)):
        print("FAIL duplicate workload in result file; refusing to lower", file=sys.stderr)
        return 1
    for report in document["results"]:
        name = report.get("workload", "<unknown>")
        # A report missing a field the budget stores decides nothing:
        # refuse it whole here instead of crashing before writing, or
        # lowering to a partial budget that later gates nothing.
        missing = [f for f in ("input_digest", "output_digest", "work", "allocations", "reallocations", "allocated_bytes") if f not in report]
        if missing:
            refused.append(f"{name}: report missing {', '.join(missing)}; refusing to lower")
            continue
        # A non-count (NaN, negative, bool, string) lowered into a budget
        # decides every later verdict: NaN passes any growth, a negative
        # budget fails unchanged code, a string crashes the gate.
        undecidable = [f for f in ("allocations", "reallocations", "allocated_bytes") if not is_count(report[f])]
        if isinstance(report["work"], dict):
            # An empty table has no non-count value for any() to catch, yet
            # is_work_count refuses it: lowered whole, it would mint a
            # budget every later check refuses, failing unchanged code.
            if not is_work_count(report["work"]):
                undecidable.append("work")
        elif not is_count(report["work"]):
            # Real reports carry a work dict; a scalar work must still be a
            # decidable count (a zero scalar is refused as no-work below).
            undecidable.append("work")
        if undecidable:
            refused.append(f"{name}: {', '.join(undecidable)} not a decidable count in report; refusing to lower")
            continue
        entry = budget_entry(report)
        old = budgets["workloads"].get(name)
        if old is None:
            # A new workload's first budget decides every later verdict:
            # a zero counter means the work never ran, not a zero budget.
            zeroed = [f for f in ("allocations", "reallocations", "allocated_bytes") if report[f] <= 0]
            if isinstance(report["work"], dict) and any(v <= 0 for v in report["work"].values()):
                zeroed.append("work")
            elif not isinstance(report["work"], dict) and report["work"] <= 0:
                zeroed.append("work")
            if zeroed:
                refused.append(f"{name}: {', '.join(zeroed)} not positive in a new-workload report; a zero budget gates nothing, refusing to lower")
                continue
            budgets["workloads"][name] = entry
            continue
        ungated = [f for f in BUDGET_FIELDS if f not in old]
        if ungated:
            refused.append(f"{name}: budget missing {', '.join(ungated)}; refusing to lower")
            continue
        bad_budget = [f for f in ("allocation_calls", "allocated_bytes") if not is_count(old[f])]
        if bad_budget:
            refused.append(f"{name}: budget {', '.join(bad_budget)} not a decidable count; refusing to lower")
            continue
        for field in ("input_digest", "output_digest", "work"):
            if old[field] != entry[field]:
                refused.append(
                    f"{name}: {field} changed; edit the budget by hand with the reason"
                )
        for field in ("allocation_calls", "allocated_bytes"):
            if entry[field] > old[field]:
                refused.append(
                    f"{name}: {field} would rise {old[field]:,} -> {entry[field]:,}"
                )
            else:
                old[field] = entry[field]
    # Either every report lowers or nothing is written: a partial lower
    # would move some verdicts on evidence the same run refused for others.
    env = document.get("environment") or {}
    if "rustc" not in env:
        refused.append("result has no environment.rustc; refusing to lower")
    # Counts from a binary this runner did not build --release carry no
    # verified profile; lowering a budget from them would gate release
    # runs on dev-build allocation counts.
    if env.get("profile") != "release-o3-thin-lto":
        refused.append(
            f"result profile {env.get('profile')!r} is not release-o3-thin-lto; refusing to lower"
        )
    if refused:
        for failure in refused:
            print(f"FAIL {failure}", file=sys.stderr)
        return 1
    budgets["rustc"] = env["rustc"]
    BUDGETS.parent.mkdir(parents=True, exist_ok=True)
    BUDGETS.write_text(json.dumps(budgets, indent=2, sort_keys=True) + "\n")
    print(f"wrote {BUDGETS}")
    return 0


def percent(before: int, after: int) -> float:
    return float("inf") if before == 0 and after else 0.0 if before == 0 else (after - before) * 100.0 / before


def command_compare(args: argparse.Namespace) -> int:
    before_doc = json.loads(Path(args.before).read_text())
    after_doc = json.loads(Path(args.after).read_text())
    # A non-finite or negative tolerance decides nothing: NaN never exceeds
    # any growth, so every regression reads as a pass.
    if not math.isfinite(args.tolerance) or args.tolerance < 0:
        print(f"FAIL tolerance {args.tolerance!r} is not a finite non-negative percent; not a comparison", file=sys.stderr)
        return 1
    # An empty pair decides nothing: no workload was compared at all.
    if not before_doc.get("results") or not after_doc.get("results"):
        print("FAIL a result file has no workloads; not a comparison", file=sys.stderr)
        return 1
    # Counts from different toolchains, profiles, flags or thread counts do
    # not compare: the same change reads as gain or regression by build, not
    # by work. Refuse whole, as with differing input digests.
    env_failures = []
    before_env = before_doc.get("environment") or {}
    after_env = after_doc.get("environment") or {}
    # Absent environment fields decide nothing: two files that both omit
    # rustc/profile/rustflags/threads compare equal while builds may
    # differ. Refuse any missing field, not only a differing one.
    for field in ("rustc", "perf", "profile", "rustflags"):
        if field not in before_env or field not in after_env:
            env_failures.append(
                f"environment {field} missing ({'before' if field not in before_env else 'after'}); not a comparison"
            )
        elif before_env[field] != after_env[field]:
            env_failures.append(
                f"environment {field} differs ({before_env.get(field)!r} != {after_env.get(field)!r}); not a comparison"
            )
    for field in ("host_target_level",):
        # An unrecorded level (field absent, or None when rustc/uname gave
        # no level) cannot prove both sides ran the same instruction set:
        # two files both omitting it compare equal while builds may differ.
        if not before_env.get(field) or not after_env.get(field):
            env_failures.append(
                f"environment {field} missing ({'before' if not before_env.get(field) else 'after'}); levels unrecorded, not a comparison"
            )
        elif before_env.get(field) != after_env.get(field):
            env_failures.append(
                f"environment {field} differs ({before_env.get(field)!r} != {after_env.get(field)!r}); not a comparison"
            )
    for field in ("threads",):
        if field not in before_doc or field not in after_doc:
            env_failures.append(f"environment {field} missing; not a comparison")
        elif before_doc[field] != after_doc[field]:
            env_failures.append(
                f"environment {field} differs ({before_doc.get(field)!r} != {after_doc.get(field)!r}); not a comparison"
            )
    # A workload record missing a field the verdict reads decides nothing.
    # A non-string workload keys the dict below by a value the table format
    # crashes on; a non-count counter (NaN delta never exceeds tolerance,
    # a negative count reads as a saving) decides nothing either.
    for side, doc in (("before", before_doc), ("after", after_doc)):
        for r in doc.get("results") or []:
            if not isinstance(r, dict) or "workload" not in r:
                env_failures.append(f"{side}: workload record without a workload name; not a comparison")
                continue
            name = r.get("workload", "<unknown>")
            if not isinstance(name, str) or not name:
                env_failures.append(f"{side}: workload name {name!r} is not a name; not a comparison")
                continue
            for field in ("input_digest", "output_digest", "work", "allocations", "reallocations", "allocated_bytes", "instructions_user"):
                if field not in r:
                    env_failures.append(f"{name}: {field} missing in {side}; not a comparison")
                elif field == "work" and not is_work_count(r[field]):
                    env_failures.append(f"{name}: work {r[field]!r} is not a count in {side}; not a comparison")
                elif field in ("allocations", "reallocations", "allocated_bytes", "instructions_user") and not is_count(r[field]):
                    env_failures.append(f"{name}: {field} {r[field]!r} is not a count in {side}; not a comparison")
    if env_failures:
        for failure in env_failures:
            print(f"FAIL {failure}", file=sys.stderr)
        return 1
    # Environment and threads were already refused above when missing or
    # differing; comparing them again here could never fire.
    before = {r["workload"]: r for r in before_doc["results"]}
    after = {r["workload"]: r for r in after_doc["results"]}
    failures: list[str] = []
    if len(before_doc["results"]) != len(before) or len(after_doc["results"]) != len(after):
        failures.append("duplicate workload in a result file, not a comparison")
    # Duplicates collapsed above would silently drop later records: refuse
    # before printing a table that reads as a full comparison.
    if failures:
        for failure in failures:
            print(f"FAIL {failure}", file=sys.stderr)
        return 1
    print(
        f"{'workload':28} {'instr before':>15} {'instr after':>15} {'delta':>8} {'allocs before':>14} {'after':>10}"
    )
    for name in sorted(before.keys() & after.keys()):
        old, new = before[name], after[name]
        delta = percent(old["instructions_user"], new["instructions_user"])
        print(
            f"{name:28} {old['instructions_user']:>15,} {new['instructions_user']:>15,} {delta:>+7.1f}% "
            f"{old['allocations']:>14,} {new['allocations']:>10,}"
        )
        if old["input_digest"] != new["input_digest"]:
            failures.append(f"{name}: inputs differ, not a comparison")
        if old["output_digest"] != new["output_digest"]:
            failures.append(f"{name}: output digest changed")
        if old["work"] != new["work"]:
            failures.append(f"{name}: fixed-work counters changed")
        if (
            new["allocations"] + new["reallocations"]
            > old["allocations"] + old["reallocations"]
        ):
            failures.append(f"{name}: allocation calls increased")
        # Fewer, larger allocations must not pass as no regression while
        # requested bytes grow without bound; the budget `check` gates this
        # counter, so `compare` must too.
        if new["allocated_bytes"] > old["allocated_bytes"]:
            failures.append(f"{name}: allocated bytes increased")
        if old["instructions_user"] == 0 or new["instructions_user"] == 0:
            failures.append(f"{name}: zero instruction count decides nothing")
        if delta > args.tolerance:
            failures.append(
                f"{name}: instructions grew {delta:.1f}% (tolerance {args.tolerance}%)"
            )
    for name in sorted(before.keys() ^ after.keys()):
        failures.append(f"{name}: present in only one result file")
    for failure in failures:
        print(f"FAIL {failure}", file=sys.stderr)
    return 1 if failures else 0


def main() -> int:
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    commands = parser.add_subparsers(dest="command", required=True)
    listing = commands.add_parser("list", help="print the workload names")
    listing.add_argument(
        "--no-build", action="store_true", help="use the already built binary"
    )
    listing.set_defaults(handler=command_list)
    run = commands.add_parser("run", help="measure workloads and write a result file")
    run.add_argument("--install", help="Legacy install directory")
    run.add_argument(
        "--label",
        default="latest",
        help="result file name under .scratch/perf-assets/results",
    )
    run.add_argument("--output", help="explicit result path")
    run.add_argument(
        "--workload", action="append", help="limit to this workload (repeatable)"
    )
    run.add_argument(
        "--repeat", type=int, default=3, help="process runs per workload (default 3)"
    )
    run.add_argument(
        "--no-build", action="store_true", help="use the already built binary"
    )
    run.add_argument("--binary", help="measure this binary (implies --no-build)")
    run.add_argument(
        "--threads",
        type=int,
        default=DEFAULT_THREADS,
        help="RAYON_NUM_THREADS for jpeg-decoder (default 1; counts include all threads)",
    )
    run.set_defaults(handler=command_run)
    check = commands.add_parser(
        "check", help="measure workloads and fail on a broken budget"
    )
    check.add_argument("--install", help="Legacy install directory")
    check.add_argument(
        "--workload", action="append", help="limit to this workload (repeatable)"
    )
    check.add_argument(
        "--repeat", type=int, default=1, help="process runs per workload (default 1)"
    )
    check.add_argument(
        "--no-build", action="store_true", help="use the already built binary"
    )
    check.add_argument("--binary", help="measure this binary (implies --no-build)")
    check.set_defaults(handler=command_check, threads=DEFAULT_THREADS)
    lower = commands.add_parser(
        "lower", help="lower the budgets to a result file (never raises them)"
    )
    lower.add_argument("result")
    lower.set_defaults(handler=command_lower)
    compare = commands.add_parser(
        "compare", help="compare two result files; exit 1 on a regression"
    )
    compare.add_argument("before")
    compare.add_argument("after")
    compare.add_argument(
        "--tolerance",
        type=float,
        default=DEFAULT_TOLERANCE_PERCENT,
        help="allowed instruction growth in percent",
    )
    compare.set_defaults(handler=command_compare)
    args = parser.parse_args()
    return int(args.handler(args))


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except subprocess.CalledProcessError as error:
        raise SystemExit(f"{error.cmd[0]} failed with exit code {error.returncode}")
    except (OSError, RuntimeError, ValueError, KeyError) as error:
        raise SystemExit(str(error))
