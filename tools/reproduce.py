"""Rebuild unsigned media in a clean directory and compare portable reports."""
import argparse
from hashlib import file_digest, sha256
import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory

from build import (DESKTOP_BASE, DESKTOP_FLAGS, PROGRAMS, ROOT, USER_FLAGS, desktop_image, parallel,
                   source_files, toolchain, user_base, user_image)

LOCK = ROOT/"tools/build-lock.json"
# Compile flags, then generated files that each payload embeds.
EFI_VARIANTS = {
    "boot": ((), ("build/desktop.bin",)),
    "live/boot": (("live",), ("build/live/programs.bin", "build/desktop.bin", "build/home.bin")),
    "installer/boot": (("installer",), ("build/installer/plan.bin",)),
    "recovery/boot": (("live", "recovery"), ("build/live/programs.bin", "build/recovery/gpt.bin")),
}
USER_PROGRAMS = ("desktop", "shell", *PROGRAMS)
OUTPUTS = {
    "build/apps.idx", "build/home.bin", "build/live/programs.bin", "build/installer/plan.bin",
    "build/recovery/gpt.bin", "build/ms5linux-x86_64.vdi", "build/ms5linux-x86_64.iso",
    "build/ms5linux-installer-x86_64.iso", "build/ms5linux-recovery-x86_64.iso",
    *(f"build/{name}.bin" for name in USER_PROGRAMS),
    *(f"build/{stem}.{ext}" for stem in EFI_VARIANTS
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
    return {name: (ROOT/name).read_bytes() for name in source_files()}


def verify_tree(root, inputs, lock):
    manifest = json.loads((root/"build/manifest.json").read_bytes())
    hashes = {name: sha256(data).hexdigest() for name, data in inputs.items()}
    outputs = {name: digest(root/name) for name in sorted(OUTPUTS)}
    compare(hashes | outputs, manifest["sha256"], "build manifest")
    if manifest["host"] != lock["host"]:
        raise ValueError("build used different host versions")
    return outputs


def portable_map(path):
    # LLD renders the zero timestamp in the host's local time zone.
    lines = path.read_bytes().splitlines()
    if (len(lines) < 3 or not lines[2].startswith(b" Timestamp is 00000000 (")
            or not lines[2].endswith(b")")):
        raise ValueError(f"unexpected link timestamp: {path.name}")
    lines[2] = b" Timestamp is 00000000"
    return b"\n".join(lines)


def check_symbols(link_map, obj, entry):
    """Require the pinned LLD public and static symbol inventory."""
    sections = link_map.split(b"Lib:Object")
    if len(sections) != 2:
        raise ValueError(f"missing link inventory for {obj}")
    found = False
    for row in sections[1].splitlines():
        fields = row.split()
        if not fields or fields == [b"Static", b"symbols"] or fields[:3] == [b"entry", b"point", b"at"]:
            continue
        if len(fields) != 4:
            raise ValueError(f"unexpected link map row for {obj}")
        if fields[1] == b"__ImageBase" and fields[-1] == b"<linker-defined>":
            continue
        if fields[-1] != obj.encode():
            raise ValueError(f"unexpected link input for {obj}: {fields[-1]!r}")
        found |= fields[1] == entry.encode()
    if not found:
        raise ValueError(f"missing link entry {entry}")


def link_inventory(root, linker=None):
    """Recreate clean links from single objects and fingerprint local intermediates."""
    def check(name):
        image = root/"build"/name
        obj = image.with_suffix(".obj")
        payload = image.read_bytes()
        link_map = portable_map(image.with_suffix(".map"))
        efi = image.suffix == ".efi"
        entry = "efi_main" if efi else image.stem
        check_symbols(link_map, obj.name, entry)
        if not efi:
            packed = desktop_image(payload) if entry == "desktop" else user_image(payload, shell=entry == "shell")
            if packed != image.with_suffix(".bin").read_bytes():
                raise ValueError(f"packed program mismatch: {name}")
            base = DESKTOP_BASE if entry == "desktop" else user_base(entry)
        if linker is not None:
            with TemporaryDirectory(prefix="ms5 link ") as folder:
                dest = Path(folder)/image.name
                flags = ["/subsystem:efi_application"] if efi else [
                    "/fixed", f"/base:{base:#x}", "/subsystem:native"]
                subprocess.run([linker, "-flavor", "link", f"/entry:{entry}", *flags,
                                "/nodefaultlib", "/timestamp:0", f"/map:{dest.stem}.map",
                                f"/out:{dest.name}", obj], cwd=folder, check=True)
                if dest.read_bytes() != payload:
                    raise ValueError(f"single-object relink mismatch: {name}")
                if portable_map(dest.with_suffix(".map")) != link_map:
                    raise ValueError(f"single-object link map mismatch: {name}")
        return f"build/{name}", dict(entry=entry, object=obj.name, object_sha256=digest(obj),
                                     image_sha256=sha256(payload).hexdigest(),
                                     map_sha256=sha256(link_map).hexdigest())
    images = [*(f"{stem}.efi" for stem in EFI_VARIANTS), *(f"{name}.exe" for name in USER_PROGRAMS)]
    return dict(parallel([(check, name) for name in images]))


def compiler_inputs(text, root, allowed):
    """Read the two rustc dep-info targets for our space-free relative guest paths."""
    dependencies = []
    for line in text.splitlines():
        if not line or (line.endswith(":") and " " not in line):
            continue  # Empty dependency rules.
        target, separator, files = line.partition(": ")
        if not separator or not target.endswith((".obj", ".d")) or not files.strip():
            raise ValueError("unsupported compiler dependency record")
        names = set()
        for item in files.split():
            path = Path(item)
            if path.anchor:
                raise ValueError(f"absolute compiler input: {item}")
            name = (root/path).resolve().relative_to(root).as_posix()
            if name not in allowed:
                raise ValueError(f"unlisted compiler input: {name}")
            names.add(name)
        dependencies.append((Path(target).suffix, names))
    if (len(dependencies) != 2 or {ext for ext, _ in dependencies} != {".obj", ".d"}
            or dependencies[0][1] != dependencies[1][1]):
        raise ValueError("inconsistent compiler dependency records")
    return dependencies[0][1]


def trace_objects(root, inputs, links):
    """Match an independent dependency-emitting compile to each verified link input."""
    rustc = toolchain()[0].resolve()
    rust_sources = {name for name in inputs if name.endswith(".rs")}
    with TemporaryDirectory(dir=root) as folder:
        def trace(name, link):
            path, options = Path(name), USER_FLAGS
            if path.suffix == ".efi":
                source = "boot/main.rs"
                cfg, embedded = EFI_VARIANTS[path.relative_to("build").with_suffix("").as_posix()]
                generated = {"build/apps.idx", "build/shell.bin", *embedded}
            elif path.stem == "desktop":
                source, cfg, generated, options = "desktop/main.rs", (), set(), DESKTOP_FLAGS
            else:
                source, cfg, generated = f"user/{path.stem}.rs", (), set()
            # Several crates are called main. A folder for each keeps the
            # compiler's temporary files apart.
            dest = Path(folder)/name.replace("/", "-")/path.with_suffix(".obj").name
            dest.parent.mkdir()
            obj = dest.relative_to(root)
            deps = obj.with_suffix(".d")
            flags = [arg for feature in cfg for arg in ("--cfg", feature)]
            subprocess.run([rustc, "--edition=2021", f"--emit=obj={obj},dep-info={deps}", f"--out-dir={obj.parent}",
                            "-Cpanic=abort", *options, *flags, source], cwd=root, check=True)
            if digest(dest) != link["object_sha256"]:
                raise ValueError(f"recompiled object mismatch: {name}")
            pictures = {name for name in inputs if path.stem == "desktop" and name.endswith(".jpg")}
            files = compiler_inputs((root/deps).read_text(encoding="utf8"), root, rust_sources | generated | pictures)
            if source not in files or not generated <= files:
                raise ValueError(f"missing compiler input: {name}")
            return name, dict(source=source, cfg=list(cfg), files=sorted(files))
        return dict(parallel([(trace, *item) for item in links.items()]))


def reproduce(local=False):
    lock = check_tools()
    original = sources()
    # Pictures are not text. Every byte of them counts.
    normalized = {name: data if name.endswith(".jpg") else data.replace(b"\r\n", b"\n") for name, data in original.items()}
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
        links = link_inventory(root, toolchain()[1].resolve())
        dependencies = trace_objects(root, normalized, links)
    if local:
        compare(outputs, verify_tree(ROOT, original, lock), "local outputs")
        compare(links, link_inventory(ROOT), "local links")
    if original != sources() or lock != check_tools():
        raise ValueError("build inputs changed during verification")
    return dict(format=3, tools=lock, inputs={k: sha256(v).hexdigest() for k, v in normalized.items()},
                outputs=outputs, links=links, dependencies=dependencies)


def compare_reports(reference, result):
    if (not isinstance(reference, dict) or reference.keys() != result.keys()
            or type(reference["format"]) is not int or reference["format"] != 3):
        raise ValueError("unsupported reproduction report")
    for key in ("tools", "inputs", "outputs", "links", "dependencies"):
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
