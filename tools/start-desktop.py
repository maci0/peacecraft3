#!/usr/bin/env python3
"""Start a packaged desktop executable on its own OS and check that it runs.

`start-desktop.py DIR TARGET` unpacks the one archive for TARGET in DIR and:

1. runs `launch plan`, which needs no assets or window: the loader must find
   every library and symbol before `main` can print anything;
2. on macOS, verifies the signature and asks the loader for each import;
3. opens the game window and requires the process to live for 20 seconds.

Exit codes: 0 all passed, 1 a check failed, 2 bad arguments.
"""

import argparse
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import zipfile

WINDOW_SECONDS = 20


def start(archive, target, directory):
    if archive.suffix == ".zip":
        with zipfile.ZipFile(archive) as bundle:
            bundle.extractall(directory)
    else:
        with tarfile.open(archive) as bundle:
            bundle.extractall(directory, filter="data")
    program = directory / ("peacecraft3.exe" if "windows" in target else "peacecraft3")
    plan = subprocess.run([program, "launch", "plan", "1.28c+tft+vanilla+vanilla"], capture_output=True, text=True, timeout=120)
    print(plan.stdout + plan.stderr, flush=True)
    if plan.returncode != 0 or not plan.stdout.startswith("mode "):
        return [f"`launch plan` exited with {plan.returncode}"]
    failures = []
    if "apple" in target:
        stubs = Path(__file__).resolve().parent / "apple-stubs" / "apple_stubs.py"
        commands = [[sys.executable, stubs, "probe", program]]
        if target.startswith("aarch64"):
            commands.append(["codesign", "--verify", "--strict", "--verbose=2", program])
        for command in commands:
            if subprocess.run(command, timeout=120).returncode != 0:
                failures.append(f"{command[0]} {command[-2]} failed")
    game = subprocess.Popen([program], cwd=directory, stdout=subprocess.PIPE,
                            stderr=subprocess.STDOUT, text=True, errors="replace")
    try:
        output, _ = game.communicate(timeout=WINDOW_SECONDS)
        failures.append(f"the game window closed by itself, exit code {game.returncode}")
    except subprocess.TimeoutExpired:
        game.kill()
        output, _ = game.communicate()
        print(f"The game window ran for {WINDOW_SECONDS} seconds.", flush=True)
    print(output[-8000:], flush=True)
    return failures


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("directory", type=Path)
    parser.add_argument("target")
    options = parser.parse_args()
    archives = [path for path in options.directory.glob(f"peacecraft3-*-{options.target}.*")
                if path.name.endswith((".zip", ".tar.gz"))]
    if len(archives) != 1:
        parser.error(f"expected one archive for {options.target} in {options.directory}, found {len(archives)}")
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as directory:
        failures = start(archives[0], options.target, Path(directory))
    for failure in failures:
        print("error: " + failure, file=sys.stderr)
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
