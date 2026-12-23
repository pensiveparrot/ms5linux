"""Run every VirtualBox suite in stages that fit a computer with 16 GB of memory.

Suites of one stage run side by side, or one after another while other programs
need the memory. One that already passed on the current build is skipped, so an
interrupted run can simply be started again. A suite that ends in a timeout runs
once more, because a machine without processor time looks like one that hangs.

--reserve says how much memory stays free for other programs. With less than
the default the machines may push other programs into the page file, which is
slow but works. A suite that waits longer than --wait seconds for its memory
counts as failed."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import ctypes
from pathlib import Path
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[1]
LOGS = ROOT/"build/suites"
RESERVE = 4096
WAIT = 900
# The numbers are what the machines of a suite reserve at one time, in MiB.
STAGES = (
    ((2048, "folder_smoke"), (2048, "desktop_smoke")),
    ((2048, "smoke", "console"), (2048, "smoke", "files"), (2048, "live_smoke")),
    ((2048, "programs_smoke"),),
    ((2048, "smoke", "history"), (2048, "smoke", "transfer"), (2048, "smoke", "upgrade")),
    ((4096, "smoke", "modes"), (1024, "rescue_smoke", "--ram-mib", "1024")),
    ((3072, "install_smoke"),),
    ((1024, "machine_smoke"),),
    ((3072, "power_test"),),  # rebuilds shared programs, so nothing may run beside it
)


def spare():
    """MiB that Windows can hand out before its page file has to grow, which
    could fill the system drive."""
    status = (ctypes.c_uint64 * 8)()  # MEMORYSTATUSEX
    status[0] = ctypes.sizeof(status)
    if not ctypes.windll.kernel32.GlobalMemoryStatusEx(ctypes.byref(status)):
        raise ctypes.WinError()
    return status[4] >> 20


def run(entry):
    """Returns True if the suite passed. Its output goes to build/suites."""
    need, *suite = entry
    name = "-".join(suite[:2] if suite[0] == "smoke" else suite[:1])
    log, passed = LOGS/f"{name}.txt", LOGS/f"{name}.ok"
    if passed.exists() and passed.stat().st_mtime > (ROOT/"build/manifest.json").stat().st_mtime:
        print(f"{name}: passed before", flush=True)
        return True
    passed.unlink(missing_ok=True)
    start = time.monotonic()
    while spare() < need + RESERVE:
        if time.monotonic() - start > WAIT:
            print(f"{name}: FAILED, other programs left only {spare()} MiB of memory", flush=True)
            return False
        time.sleep(5)
    for attempt in range(2):
        start = time.monotonic()
        with log.open("w", encoding="utf-8") as output:
            code = subprocess.run([sys.executable, ROOT/f"tools/{suite[0]}.py", *suite[1:]],
                                  stdout=output, stderr=subprocess.STDOUT).returncode
        # A machine that got no time from a busy computer looks like one that
        # hangs. Only a second timeout in a row counts.
        if code == 0 or attempt or "TimeoutError" not in log.read_text(encoding="utf-8", errors="replace")[-400:]:
            break
        print(f"{name}: timed out after {time.monotonic() - start:.0f} s, once more", flush=True)
    print(f"{name}: {'passed' if code == 0 else 'FAILED'} in {time.monotonic() - start:.0f} s", flush=True)
    if code == 0:
        passed.touch()
    else:
        print("".join(log.read_text(encoding="utf-8", errors="replace").splitlines(True)[-12:]), flush=True)
    return code == 0


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--reserve", type=int, default=RESERVE, metavar="MiB", help="memory left to other programs (default: %(default)s)")
    parser.add_argument("--wait", type=int, default=WAIT, metavar="SECONDS", help="patience for memory, per suite (default: %(default)s)")
    options = parser.parse_args()
    RESERVE, WAIT = options.reserve, options.wait
    LOGS.mkdir(parents=True, exist_ok=True)
    results = []
    for stage in STAGES:
        together = spare() >= RESERVE + sum(entry[0] for entry in stage)
        with ThreadPoolExecutor(len(stage) if together else 1) as pool:
            results += pool.map(run, stage)
    sys.exit(0 if all(results) else 1)
