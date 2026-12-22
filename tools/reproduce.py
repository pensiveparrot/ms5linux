"""Rebuild unsigned media in a clean directory and compare portable reports."""
import argparse
from hashlib import file_digest, sha256
import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory

from build import PROGRAMS, ROOT, toolchain

LOCK = ROOT/"tools/build-lock.json"
OUTPUTS = {
    "build/apps.idx", "build/live/programs.bin", "build/installer/plan.bin",
    "build/recovery/gpt.bin", "build/ms5linux-x86_64.vdi", "build/ms5linux-x86_64.iso",
    "build/ms5linux-installer-x86_64.iso", "build/ms5linux-recovery-x86_64.iso",
    *(f"build/{name}.bin" for name in ("shell", *PROGRAMS)),
    *(f"build/{folder}boot.{ext}" for folder in ("", "live/", "installer/", "recovery/")
      for ext in ("obj", "efi")),
}


def digest(path):
    with path.open("rb") as stream:
        return file_digest(stream, "sha256").hexdigest()


def compare(expected, actual, label):
    if not isinstance(expected, dict) or not isinstance(actual, dict):
        raise ValueError(f"invalid {label}")
    changed = [key for key in sorted(expected.keys() | actual.keys())
               if key not in expected or key not in actual or expected[key] != actual[key]]
    if changed:
        raise ValueError(f"{label} mismatch: " + ", ".join(changed))


def check_tools():
    rustc, linker = toolchain()
    python = Path(sys.base_prefix)
    paths = [Path(sys.executable), python/"python313.dll", rustc, linker,
             *rustc.parent.glob("*.dll"), *(linker.parent.parent/"lib").glob("libcore-*")]
    lock = json.loads(LOCK.read_bytes())
    compare(lock["sha256"], {p.name: digest(p) for p in paths}, "host binaries")
    host = [sys.version, *(subprocess.check_output(cmd, text=True).strip() for cmd in
                           ([rustc, "-V"], [linker, "-flavor", "link", "--version"]))]
    if host != lock["host"]:
        raise ValueError("host version mismatch")
    return lock


def sources():
    paths = [*ROOT.glob("boot/*.rs"), *ROOT.glob("user/*.rs"),
             ROOT/"protocol/ms5p/lib.rs", ROOT/"tools/build.py", ROOT/"tools/live_iso.py", ROOT/"tools/vdi.py"]
    return {p.relative_to(ROOT).as_posix(): p.read_bytes() for p in paths}


def verify_tree(root, inputs, lock):
    manifest = json.loads((root/"build/manifest.json").read_bytes())
    hashes = {name: sha256(data).hexdigest() for name, data in inputs.items()}
    outputs = {name: digest(root/name) for name in sorted(OUTPUTS)}
    compare(hashes | outputs, manifest["sha256"], "build manifest")
    if manifest["host"] != lock["host"]:
        raise ValueError("build used different host versions")
    return outputs


def reproduce(local=False):
    lock = check_tools()
    original = sources()
    normalized = {name: data.replace(b"\r\n", b"\n") for name, data in original.items()}
    with TemporaryDirectory(prefix="ms5 clean ") as folder:
        root = Path(folder).resolve()
        for name, data in normalized.items():
            dest = root/name
            dest.parent.mkdir(parents=True, exist_ok=True)
            dest.write_bytes(data)
        env = dict(os.environ, RUST_TOOLCHAIN=str(toolchain()[0].parent.parent.resolve()))
        subprocess.run([sys.executable, "-ESsB", root/"tools/build.py"], cwd=root,
                       env=env, stdout=sys.stderr, check=True)
        outputs = verify_tree(root, normalized, lock)
    if local:
        compare(outputs, verify_tree(ROOT, original, lock), "local outputs")
    if original != sources() or lock != check_tools():
        raise ValueError("build inputs changed during verification")
    return dict(format=1, tools=lock, inputs={k: sha256(v).hexdigest() for k, v in normalized.items()},
                outputs=outputs)


def compare_reports(reference, result):
    if (not isinstance(reference, dict) or reference.keys() != result.keys()
            or type(reference["format"]) is not int or reference["format"] != 1):
        raise ValueError("unsupported reproduction report")
    for key in ("tools", "inputs", "outputs"):
        compare(reference[key], result[key], key)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--local", action="store_true", help="also verify the existing build tree")
    parser.add_argument("--compare", type=Path, help="compare with a reference report")
    parser.add_argument("--output", type=Path, help="write to a new file instead of stdout")
    args = parser.parse_args()
    try:
        report = reproduce(args.local)
        if args.compare:
            compare_reports(json.loads(args.compare.read_bytes()), report)
        data = json.dumps(report, sort_keys=True, indent=2)
        if args.output:
            with args.output.open("x", encoding="utf8", newline="\n") as stream:
                print(data, file=stream)
        else:
            print(data)
    except (OSError, ValueError, KeyError, subprocess.CalledProcessError) as error:
        parser.error(str(error))
