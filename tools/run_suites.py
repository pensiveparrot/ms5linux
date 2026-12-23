"""Run every VirtualBox suite in stages that fit a computer with 16 GB of memory.

Suites of one stage run side by side. One that already passed on the current
build is skipped, so an interrupted run can simply be started again."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[1]
LOGS = ROOT/"build/suites"
STAGES = (
    (("folder_smoke",), ("desktop_smoke",)),
    (("smoke", "console"), ("smoke", "files"), ("live_smoke",)),
    (("smoke", "history"), ("smoke", "transfer"), ("smoke", "modes")),
    (("smoke", "upgrade"), ("rescue_smoke", "--ram-mib", "1024")),
    (("install_smoke",),),
    (("machine_smoke",),),  # its manager wants 5 GB of free memory
    (("power_test",),),  # rebuilds shared programs, so nothing may run beside it
)


def run(suite):
    """Returns True if the suite passed. Its output goes to build/suites."""
    name = "-".join(suite[:2] if suite[0] == "smoke" else suite[:1])
    log, passed = LOGS/f"{name}.txt", LOGS/f"{name}.ok"
    if passed.exists() and passed.stat().st_mtime > (ROOT/"build/manifest.json").stat().st_mtime:
        print(f"{name}: passed before", flush=True)
        return True
    passed.unlink(missing_ok=True)
    start = time.monotonic()
    with log.open("w", encoding="utf-8") as output:
        code = subprocess.run([sys.executable, ROOT/f"tools/{suite[0]}.py", *suite[1:]],
                              stdout=output, stderr=subprocess.STDOUT).returncode
    print(f"{name}: {'passed' if code == 0 else 'FAILED'} in {time.monotonic() - start:.0f} s", flush=True)
    if code == 0:
        passed.touch()
    else:
        print("".join(log.read_text(encoding="utf-8", errors="replace").splitlines(True)[-12:]), flush=True)
    return code == 0


if __name__ == "__main__":
    argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter).parse_args()
    LOGS.mkdir(parents=True, exist_ok=True)
    results = []
    for stage in STAGES:
        with ThreadPoolExecutor(len(stage)) as pool:
            results += pool.map(run, stage)
    sys.exit(0 if all(results) else 1)
