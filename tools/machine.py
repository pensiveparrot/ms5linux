"""Manage stopped ms5linux machine profiles offline. VM execution is unavailable."""
import argparse
from contextlib import contextmanager, ExitStack
from hashlib import file_digest, sha256
import json
import os
from pathlib import Path
import re
from shutil import disk_usage
import stat
from tempfile import TemporaryDirectory
from uuid import UUID, uuid4

import firmware
import managed
import vdi
from build import OUT
from prepare_target import inspect_plan, new_marker, provision, verified_plan
from rescue import inspect_snapshots

DEFAULT = Path.home() / ".ms5linux" / "machines"
HOST_RESERVE_MIB = 1024
DEVICES = dict(firmware="x86_64-uefi", storage="ahci", video_mib=128,
               input="ps2", network=False, shared_folders=False)


def limits(available=False):
    """Keep one GiB and the framebuffer outside guest RAM."""
    if os.name == "nt":
        import ctypes
        # MEMORYSTATUSEX has two DWORDs followed by seven DWORDLONGs.
        status = (ctypes.c_uint64 * 8)()
        status[0] = ctypes.sizeof(status)
        if not ctypes.windll.kernel32.GlobalMemoryStatusEx(ctypes.byref(status)):
            raise ctypes.WinError()
        memory = status[2 if available else 1]
    else:
        pages = os.sysconf("SC_AVPHYS_PAGES" if available else "SC_PHYS_PAGES")
        memory = pages * os.sysconf("SC_PAGE_SIZE")
    return os.process_cpu_count() or 1, memory // vdi.BLOCK - HOST_RESERVE_MIB - DEVICES["video_mib"]


def resources(cpu, ram, *, available=False):
    check_resources(cpu, ram, *limits(available))


def check_resources(cpu, ram, cores, memory):
    if not 1 <= cpu <= cores:
        raise ValueError(f"choose between 1 and {cores} vCPUs")
    if memory < 512:
        raise ValueError("insufficient host memory, free RAM before retrying")
    if not 512 <= ram <= memory:
        raise ValueError(f"choose between 512 and {memory} MiB of guest RAM")


def optical(path):
    if (path.suffix.lower() != ".iso"
            or (os.name == "nt" and (str(path).startswith("\\\\") or os.path.isreserved(path)))
            or not stat.S_ISREG(path.lstat().st_mode)):
        raise ValueError("select a regular .iso file")
    with path.open("rb") as stream:
        before = os.fstat(stream.fileno())
        stream.seek(16 * 2048)
        if before.st_size % 2048 or stream.read(7) != b"\x01CD001\x01":
            raise ValueError("expected an ISO 9660 primary descriptor at sector 16")
        stream.seek(0)
        digest = file_digest(stream, "sha256").hexdigest()
        after = os.fstat(stream.fileno())
        if (before.st_size, before.st_mtime_ns) != (after.st_size, after.st_mtime_ns):
            raise ValueError("ISO changed during inspection")
    return dict(path=str(path.absolute()), sha256=digest, read_only=True)


def boot_order(order, first):
    if first and first not in order:
        raise ValueError("attach the selected boot medium first")
    return sorted(order, key=lambda medium: medium != first)


def boot_binding(item, medium):
    if medium not in ("iso", "disk") or not item[medium]:
        raise ValueError("attach the one-time boot medium first")
    media = item[medium]
    return dict(medium=medium, path=media["path"],
                identity=media["sha256" if medium == "iso" else "uuid"])


@contextmanager
def registry(root):
    root.mkdir(mode=0o700, parents=True, exist_ok=True)
    with (root/"registry.lock").open("a+b") as lock:
        lock.seek(0)
        if os.name == "nt":
            import msvcrt
            msvcrt.locking(lock.fileno(), msvcrt.LK_NBLCK, 1)
        else:
            import fcntl
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        path = root/"machines.json"
        try:
            doc = json.loads(path.read_text(encoding="utf8"))
        except FileNotFoundError:
            doc = dict(version=1, machines={})
        try:
            if doc["version"] != 1 or not isinstance(doc["machines"], dict):
                raise ValueError("unsupported registry version or format")
            managed.validate(root, doc)
            firmware.validate(doc)
            names, disks = set(), set()
            for key, item in doc["machines"].items():
                if (str(UUID(key)) != key or item["id"] != key or item["devices"] != DEVICES
                        or not isinstance(item["name"], str) or type(item["cpus"]) is not int
                        or type(item["ram_mib"]) is not int or item["state"] != "stopped"):
                    raise ValueError("invalid machine configuration")
                name = item["name"].casefold()
                if not name.strip() or name in names:
                    raise ValueError("empty or duplicate machine name")
                names.add(name)
                media = [kind for kind in ("disk", "iso") if item[kind] is not None]
                if type(item["boot_order"]) is not list or sorted(item["boot_order"]) != media:
                    raise ValueError("invalid saved boot order")
                if "boot_next" in item and item["boot_next"] != boot_binding(item, item["boot_next"]["medium"]):
                    raise ValueError("invalid one-time boot binding")
                for kind in media:
                    if not Path(item[kind]["path"]).is_absolute():
                        raise ValueError("expected absolute media path")
                if item["disk"]:
                    disk_id = UUID(item["disk"]["uuid"])
                    if (disk_id in disks or item["disk"]["format"] not in ("dynamic", "fixed")
                            or type(item["disk"]["capacity_bytes"]) is not int):
                        raise ValueError("duplicate or invalid disk attachment")
                    disks.add(disk_id)
                if item["iso"] and (item["iso"]["read_only"] is not True
                                    or len(item["iso"]["sha256"]) != 64):
                    raise ValueError("expected read-only ISO")
        except (TypeError, KeyError, AttributeError) as error:
            raise ValueError("invalid machine registry") from error
        if managed.reconcile(doc):
            save(root, doc)
        yield doc


def save(root, doc):
    with TemporaryDirectory(dir=root) as folder:
        stage = Path(folder)/"machines.json"
        with stage.open("x", encoding="utf8") as stream:
            json.dump(doc, stream, indent=2)
            stream.flush()
            os.fsync(stream.fileno())
        os.replace(stage, root/"machines.json")


def publish_disk(root, doc, disk, builder):
    """Publish only after recording the staged identity, before registering the VM."""
    target = Path(disk["path"])
    with TemporaryDirectory(dir=root, prefix=managed.STAGE_PREFIX) as folder:
        image_path = Path(folder)/target.name
        if builder is None:
            image = vdi.create(image_path, disk["capacity_bytes"] // vdi.BLOCK,
                               fixed=disk["format"] == "fixed")
        else:
            image = builder(image_path, disk)
        key = str(image.disk_id)
        if key in doc["managed_disks"] or any(managed.references(doc, dict(path=str(target), uuid=key))):
            raise ValueError("new disk conflicts with existing media")
        disk["uuid"] = key
        with vdi.locked(image_path) as stream:
            stats = os.fstat(stream.fileno())
            record = dict(disk, file_id=managed.identity(stats))
            managed.verify(record, vdi.parse(stream).info(), stats)
            stream.seek(0)
            pending = dict(action="create", uuid=key, folder=Path(folder).name,
                           sha256=file_digest(stream, "sha256").hexdigest())
            doc["managed_disks"][key] = record
            save(root, dict(doc, pending_disk=pending))
        # Windows rename refuses an existing destination. On POSIX link
        # exclusively so a concurrent creator can never be overwritten.
        if os.name == "nt":
            os.rename(image_path, target)
        else:
            os.link(image_path, target)


def open_disk(stack, path, expected=None, *, inventory=None):
    stream = stack.enter_context(vdi.locked(path))
    image = vdi.parse(stream)
    info = dict(path=str(path.absolute()), **image.info())
    if inventory is not None:
        record = inventory.get(info["uuid"])
        if record:
            if Path(record["path"]) != path.absolute():
                raise ValueError("use the registered disk path or clone this disk")
            managed.verify(record, info, os.fstat(stream.fileno()))
            expected = record
        elif path.resolve().name.lower().startswith(managed.PREFIX):
            raise ValueError("managed disk belongs to another registry or was replaced")
    if expected and "target_id" in expected:
        sector = image.read(stream, 0)[:512]
        digest = sha256(sector).hexdigest()
        if digest == expected.get("marker_sha256") and sector[8:24].decode("ascii") == expected["target_id"]:
            info.update(target_id=expected["target_id"], marker_sha256=digest,
                        mbr_sha256=expected.get("mbr_sha256"))
        elif digest != expected.get("mbr_sha256"):
            raise ValueError("installer target marker changed, inspect the disk")
    return stream, image, info


def remaining_growth(disk):
    return vdi.DATA + disk["capacity_bytes"] - disk["file_bytes"]


def plan_disk(root, owner, size, fixed, allocated):
    if not 1 <= size <= vdi.MAX_BLOCKS:
        raise ValueError(f"choose between 1 and {vdi.MAX_BLOCKS} MiB of disk capacity")
    required = vdi.DATA + allocated*vdi.BLOCK
    if disk_usage(root).free < required:
        raise ValueError(f"free at least {required // vdi.BLOCK} MiB for this disk")
    return dict(path=str(root/(managed.PREFIX + owner+".vdi")), format="fixed" if fixed else "dynamic",
                capacity_bytes=size*vdi.BLOCK, allocated_blocks=allocated, file_bytes=required)


def nonzero_blocks(stream, source):
    """Use the same logical block selection for space estimates and dynamic clones."""
    for i, slot in enumerate(source.slots):
        if slot < vdi.FREE-1 and source.read(stream, i) != vdi.ZERO:
            yield i


def open_managed_disk(doc, stack, key):
    record = managed.lookup(doc, key)
    path = Path(record["path"])
    stream, source, info = open_disk(stack, path, inventory=doc["managed_disks"])
    if info["uuid"] != key:
        raise ValueError("disk identity changed")
    return stream, source, info


def disk_space(doc, stack, key, scan):
    stream, source, info = open_managed_disk(doc, stack, key)
    path = Path(info["path"])
    growth = remaining_growth(info)
    if scan:
        count = sum(1 for _ in nonzero_blocks(stream, source))
        info["mapped_zero_blocks"] = info["allocated_blocks"] - count
        info["dynamic_clone_bytes"] = vdi.DATA + count * vdi.BLOCK
    free = disk_usage(path.parent).free
    info.update(host_allocated_bytes=managed.host_allocation(stream), host_free_bytes=free,
                remaining_growth_bytes=growth, growth_shortfall_bytes=max(0, growth-free))
    if scan:
        info["clone_shortfall_bytes"] = max(0, info["dynamic_clone_bytes"]-free)
    return info


def clone_builder(stream, source, fixed, *, marker=None):
    # Keep the source locked until save.
    size = len(source.slots)
    mapped = range(size) if fixed else list(nonzero_blocks(stream, source))

    def read(index):
        block = source.read(stream, index)
        if index == 0 and marker is not None:
            return marker + block[512:]
        return block

    def build_clone(path, _disk):
        result = vdi.publish(path, size, mapped, read, fixed=fixed)
        if result.disk_id == source.disk_id:
            raise ValueError("clone must have an independent UUID")
        return result

    return len(mapped), build_clone


def staged_source(root, doc, stack, folder):
    if any(record.get("recovered_folder") == folder for record in doc["managed_disks"].values()):
        raise ValueError("staging directory already registered")
    path, cleanup = managed.candidate(root, folder)
    stream, image, info = open_disk(stack, path)
    stats = os.fstat(stream.fileno())
    if (managed.candidate(root, folder) != (path, cleanup)
            or not os.path.samestat(stats, path.lstat())):
        raise ValueError("staged disk has aliases or changed during review")
    info.update(cleanup)
    if info["uuid"] in doc["managed_disks"] or any(managed.references(doc, info)):
        raise ValueError("staged disk conflicts with registered media")
    stream.seek(0)
    info.update(file_id=managed.identity(stats), sha256=file_digest(stream, "sha256").hexdigest())
    return stream, image, info


def standalone_disk(root, doc, stack, args):
    builder = source_info = None
    if args.action == "create-disk":
        size = args.size_mib
        fixed = args.format == "fixed"
        allocated = size if fixed else 0
    else:
        if args.action == "salvage-disk":
            stream, source, source_info = staged_source(root, doc, stack, args.folder)
            fixed = source.fixed
        else:
            path = args.disk
            if args.disk_id is not None:
                path = Path(managed.lookup(doc, args.disk_id)["path"])
            stream, source, source_info = open_disk(stack, path, inventory=doc["managed_disks"])
            if args.disk_id is not None and source_info["uuid"] != args.disk_id:
                raise ValueError("clone source identity changed")
            fixed = source.fixed if args.format is None else args.format == "fixed"
        size = len(source.slots)
        allocated, builder = clone_builder(stream, source, fixed)
    disk = plan_disk(root, str(uuid4()), size, fixed, allocated)
    if args.action == "salvage-disk":
        binding = json.dumps(["salvage-disk", source_info], sort_keys=True)
        token = sha256(binding.encode()).hexdigest()
        if args.confirm is None:
            del disk["path"]  # A new destination name is generated at confirmation.
            return dict(saved=False, clone_source=source_info, disk=disk, confirmation=token,
                        warning="Original contents unverified. Only copy a stage you recognize.")
        if args.confirm != token:
            raise ValueError("staged disk changed or confirmation invalid, review again")
    elif args.review:
        return dict(saved=False, disk=disk, clone_source=source_info)
    publish_disk(root, doc, disk, builder)
    try:
        save(root, doc)
    except OSError as error:
        raise OSError("disk published, reopen disks to recover the inventory") from error
    return disk


def verify_media(item, stack, *, verify_iso=True, inventory=None):
    stream = image = None
    if item["disk"]:
        stream, image, current = open_disk(stack, Path(item["disk"]["path"]), item["disk"], inventory=inventory)
        for key in ("uuid", "capacity_bytes", "format"):
            if current[key] != item["disk"][key]:
                raise ValueError("disk identity or geometry changed, review attachment")
        item["disk"] = current
    if verify_iso and item["iso"] and optical(Path(item["iso"]["path"])) != item["iso"]:
        raise ValueError("ISO changed, review attachment")
    return stream, image


def profile_name(machines, requested, current_id=None):
    name = requested.strip()
    if not name or len(name) > 80 or not name.isprintable():
        raise ValueError("choose a printable name of 1 to 80 characters")
    key = name.casefold()
    if key in machines or any(m["id"] != current_id and m["name"].casefold() == key
                              for m in machines.values()):
        raise ValueError("machine name already registered")
    return name


def find(machines, selector):
    matches = [item for item in machines.values()
               if selector == item["id"] or selector.casefold() == item["name"].casefold()]
    if len(matches) != 1:
        raise ValueError("select one registered machine by name or ID")
    return matches[0]


def preset_disk(args, item, stack, inventory):
    """Plan under the registry lock. Keep source handles open through staged publication."""
    if args.iso or (args.boot_next or args.boot_first) == "disk":
        raise ValueError("the ms5linux preset selects its own ISO and boots it first")
    kind = "recovery" if args.recover_from else "installer"
    item["iso"] = optical(OUT/f"ms5linux-{kind}-x86_64.iso")
    if kind == "installer":
        plan = verified_plan(item["iso"]["sha256"])
        allocated, report = 1, None
        if args.resume_from:
            path, expected = args.resume_from
            stream, source, _ = open_disk(stack, Path(path), inventory=inventory)
            report = inspect_plan(stream, source, plan)
            if report["state"] != "resumable":
                raise ValueError("expected an interrupted matching installation, inspect the source")
            if expected != report["target_id"]:
                raise ValueError("source target ID changed, inspect the source")
            label, replacement = new_marker(plan)
            if label == expected:
                raise ValueError("resume clone needs a new target ID")
            allocated, clone = clone_builder(stream, source, False, marker=replacement)

        def build_target(path, disk):
            if args.resume_from:
                image, target_id = clone(path, disk), label
            else:
                image, target_id = provision(path, plan)
            marker = vdi.read_sector(path, 0)
            # The plan publishes the protective MBR over the marker last.
            disk.update(target_id=target_id, marker_sha256=sha256(marker).hexdigest(),
                        mbr_sha256=sha256(plan[-512:]).hexdigest())
            return image

        return allocated, build_target, report

    hashes = json.loads((OUT/"manifest.json").read_text())["sha256"]
    if item["iso"]["sha256"] != hashes["build/ms5linux-recovery-x86_64.iso"]:
        raise ValueError("rebuild the recovery ISO before cloning")
    stream = stack.enter_context(vdi.locked(args.recover_from))
    source = vdi.parse(stream)
    if len(source.slots) != 65536:
        raise ValueError("recovery requires a 64 GiB installed disk")
    source_report, _, _ = inspect_snapshots(stream, source)
    allocated, builder = clone_builder(stream, source, False)
    return allocated, builder, source_report


def decode_plan(raw):
    match = re.fullmatch(rb"MS5VM001 ([1-9][0-9]{0,2}) ([1-9][0-9]{0,6}) "
                         rb"(dynamic|fixed|install|live) (0|[1-9][0-9]{0,5})", raw)
    if not match:
        raise ValueError("invalid MS5VM001 profile")
    cpu, ram, mode, size = int(match[1]), int(match[2]), match[3], int(match[4])
    if (cpu > 256 or not 512 <= ram <= 1048576 or size > vdi.MAX_BLOCKS
            or (mode == b"live") != (size == 0)
            or mode == b"install" and size != 65536):
        raise ValueError("invalid guest VM settings")
    return cpu, ram, mode, size


def compare(required, available):
    return dict(required=required, available=available,
                remaining=max(0, available - required), shortfall=max(0, required - available))


def compute_budget(plans):
    """Compare simultaneous requests with a sample, without reserving resources."""
    cores, ram = limits(available=True)
    # Recover the original available sample before clamping guest capacity.
    available = ram + HOST_RESERVE_MIB + DEVICES["video_mib"]
    reserve = HOST_RESERVE_MIB + len(plans)*DEVICES["video_mib"] if plans else 0
    guest = sum(p["ram_mib"] for p in plans)
    return dict(cpus=compare(sum(p["cpus"] for p in plans), cores),
                ram_mib=compare(guest, max(0, available - reserve) if plans else max(0, ram)),
                total_ram_mib=compare(guest + reserve, available))


def check_group(doc, stack, selectors):
    """Hold every selected VDI lock through the last media and resource check."""
    machines = [find(doc["machines"], selector).copy() for selector in selectors]
    if len({item["id"] for item in machines}) != len(machines):
        raise ValueError("duplicate machine in group")
    volumes = {}
    for item in machines:
        if not item["boot_order"]:
            raise ValueError(f"{item['name']}: attach a disk or ISO before checking this profile")
        if item["cpus"] < 1 or item["ram_mib"] < 512:
            raise ValueError(f"{item['name']}: invalid CPU or RAM configuration")
        try:
            stream, _ = verify_media(item, stack, inventory=doc["managed_disks"])
        except OSError as error:
            raise OSError(f"{item['name']}: {error}") from error
        except ValueError as error:
            raise ValueError(f"{item['name']}: {error}") from error
        item["effective_boot_order"] = boot_order(item["boot_order"], item.get("boot_next", {}).get("medium"))
        if stream is None:
            continue
        disk = item["disk"]
        device = os.fstat(stream.fileno()).st_dev
        if device not in volumes:
            volumes[device] = dict(disks=[], free=disk_usage(Path(disk["path"]).parent).free, growth=0)
        volume = volumes[device]
        volume["disks"].append(disk["uuid"])
        volume["growth"] += remaining_growth(disk)
    return dict(machines=machines, budget=compute_budget(machines), execution_available=False,
                volumes=[dict(disks=v["disks"], growth_bytes=compare(v["growth"], v["free"]))
                         for v in volumes.values()])


def guest_plans(root, machines, report, files, selection=()):
    """Check individual imports and the combined budget of the requested plans."""
    selected = set(selection)
    if len(selected) != len(selection):
        raise ValueError("duplicate VM plan")
    cores, memory = limits()
    free = disk_usage(root).free
    plans, rejected, names = [], [], {}
    registered = {key for m in machines.values() for key in (m["name"].casefold(), m["id"])}
    installer_errors = None
    for filename, raw in sorted(files.items()):
        name = filename.decode("ascii")
        if selected and name not in selected:
            continue
        if not raw.startswith(b"MS5VM001 "):
            if selected:
                raise ValueError(f"invalid VM plan: {name}")
            continue
        try:
            cpu, ram, mode, size = decode_plan(raw)
        except ValueError:
            if selected:
                raise ValueError(f"invalid VM plan: {name}")
            rejected.append(name)
            continue
        names.setdefault(name.casefold(), []).append(name)
        issues = []
        if name.casefold() in registered:
            issues.append("machine name already registered")
        try:
            check_resources(cpu, ram, cores, memory)
        except ValueError as error:
            issues.append(str(error))
        if mode == b"install" and installer_errors is None:
            installer_errors = []
            try:
                verified_plan(optical(OUT/"ms5linux-installer-x86_64.iso")["sha256"])
            except (OSError, ValueError, KeyError, TypeError):
                installer_errors.append("rebuild the installer before importing")
        if mode == b"install":
            issues.extend(installer_errors)
        allocated = size if mode == b"fixed" else int(mode == b"install")
        header = 0 if mode == b"live" else vdi.DATA
        initial = header + allocated*vdi.BLOCK
        if mode == b"live":
            issues.append("select a read-only ISO with --iso before importing")
        if initial > free:
            issues.append(f"free at least {initial // vdi.BLOCK} MiB for this disk")
        plans.append(dict(name=name, cpus=cpu, ram_mib=ram, mode=mode.decode("ascii"),
                          capacity_bytes=size*vdi.BLOCK, initial_bytes=initial,
                          maximum_bytes=header + size*vdi.BLOCK, issues=issues))
    missing = selected.difference(p["name"] for p in plans)
    if missing:
        raise ValueError(f"absent VM plan: {min(missing)}")
    totals = {key: sum(plan[key] for plan in plans)
              for key in ("capacity_bytes", "initial_bytes", "maximum_bytes")}
    totals["initial_shortfall_bytes"] = max(0, totals["initial_bytes"] - free)
    return dict(source_uuid=report["source_uuid"], generation=report["selected"],
                host=dict(cpus=cores, guest_ram_mib=max(0, memory), free_bytes=free),
                budget=dict(**compute_budget(plans), initial_bytes=compare(totals["initial_bytes"], free),
                            maximum_bytes=compare(totals["maximum_bytes"], free)),
                name_conflicts=[group for group in names.values() if len(group) > 1],
                plans=plans, rejected=rejected, totals=totals)


def guest_profile(args, report, files):
    """Read a bounded MS5VM001 record. Only numeric settings and a mode cross hosts."""
    if not re.fullmatch(r"[A-Za-z0-9_.-]{1,16}", args.name) or args.name in (".", ".."):
        raise ValueError("invalid guest profile name")
    raw = files.get(args.name.encode("ascii"))
    if raw is None:
        raise ValueError("guest profile absent from newest valid snapshot")
    cpu, ram, mode, size = decode_plan(raw)
    # Use normal creation defaults and validation. Never interpret guest text
    # as CLI flags, media paths, registry keys or device configuration.
    host_name = args.name if args.host_name is None else args.host_name
    create = parser().parse_args(["create", "--", host_name])
    create.cpus, create.ram_mib = cpu, ram
    if mode == b"install" and (args.iso or (args.boot_next or args.boot_first) == "disk"):
        raise ValueError("installer plans select the built installer ISO and boot it first")
    create.iso, create.boot_first = args.iso, args.boot_first
    create.boot_next = args.boot_next
    if mode == b"live" and args.disk_id is not None:
        raise ValueError("live plans cannot attach a disk")
    if args.disk_id is not None:
        if mode == b"install":
            raise ValueError("installer plans require a fresh target")
        if args.disk_id == report["source_uuid"]:
            raise ValueError("the plan source cannot be its own boot disk")
        create.disk_id = args.disk_id
    if mode == b"install":
        create.install_ms5 = True
    elif mode == b"live":
        create.diskless = True
    elif mode == b"fixed":
        create.fixed_mib = size
    else:
        create.size_mib = size
    source = dict(path=str(args.source.absolute()), uuid=report["source_uuid"],
                  generation=report["selected"], name=args.name, record=raw.decode("ascii"))
    return create, source


def save_profile(root, doc, item, new_disk):
    doc["machines"][item["id"]] = item
    try:
        save(root, doc)
    except OSError as error:
        if new_disk:
            raise OSError("disk published without a profile, reopen disks to recover it") from error
        raise
    return item


def clone_profile(root, doc, stack, args, item):
    source = find(doc["machines"], args.source).copy()
    resources(source["cpus"], source["ram_mib"])
    stream, image = verify_media(source, stack, inventory=doc["managed_disks"])
    for field in ("cpus", "ram_mib", "iso", "boot_order"):
        item[field] = source[field]
    if stream is not None:
        if "target_id" in source["disk"] or image.read(stream, 0).startswith(b"MS5NEW01"):
            raise ValueError("use the installer preset for a prepared target")
        fixed = image.fixed if args.format is None else args.format == "fixed"
        allocated, builder = clone_builder(stream, image, fixed)
        item["disk"] = plan_disk(root, item["id"], len(image.slots), fixed, allocated)
    elif args.format is not None:
        raise ValueError("cannot convert a diskless profile")
    if args.review:
        return dict(saved=False, machine=item, source_id=source["id"], clone_source=source["disk"])
    if stream is not None:
        publish_disk(root, doc, item["disk"], builder)
    return save_profile(root, doc, item, stream is not None)


def run(args):
    root = args.root.absolute()
    with registry(root) as doc, ExitStack() as stack:
        machines = doc["machines"]
        action = args.action
        if action == "list":
            return list(machines.values())
        inventory = doc["managed_disks"]
        if action == "check-group":
            return check_group(doc, stack, args.machines)
        if action == "disks":
            return managed.inventory(doc)
        if action == "compare-disks":
            if args.left == args.right:
                raise ValueError("select two distinct managed disks")
            left, a, _ = open_managed_disk(doc, stack, args.left)
            right, b, _ = open_managed_disk(doc, stack, args.right)
            return vdi.compare_images(left, a, right, b)
        if action == "disk-space":
            return disk_space(doc, stack, args.uuid, args.scan)
        if action == "staging":
            return managed.staging(root, doc)
        if action in ("create-disk", "clone-disk", "salvage-disk"):
            return standalone_disk(root, doc, stack, args)
        if action == "delete-disk":
            return managed.remove(doc, args.uuid, args.confirm, lambda state: save(root, state))
        if action == "recover-disk":
            return managed.recover(doc, args.uuid, args.confirm)
        incoming = None
        if action in ("guest-plans", "import-profile"):
            stream = stack.enter_context(vdi.locked(args.source))
            report, _, files = inspect_snapshots(stream, vdi.parse(stream))
            if action == "guest-plans":
                return guest_plans(root, machines, report, files, args.select)
            confirmation = args.confirm
            args, incoming = guest_profile(args, report, files)
        creating = args.action in ("create", "clone-profile")
        if creating:
            name = profile_name(machines, args.name)
            item = dict(id=str(uuid4()), name=name, cpus=2, ram_mib=4096, devices=DEVICES,
                        state="stopped", boot_order=[], disk=None, iso=None)
            if action == "clone-profile":
                return clone_profile(root, doc, stack, args, item)
        else:
            item = find(machines, args.name)
            if action == "show":
                return item
            if action == "firmware":
                result = firmware.access(doc, item["id"], args)
                if args.value is not None or args.delete:
                    save(root, doc)
                return result
            if action == "unregister":
                del machines[item["id"]]
                doc.get("firmware", {}).pop(item["id"], None)
                save(root, doc)
                return dict(unregistered=item["id"], media_preserved=True)
            if action in ("check", "consume-boot"):
                resources(item["cpus"], item["ram_mib"], available=True)
                if not item["boot_order"]:
                    raise ValueError("attach a disk or ISO before checking this profile")
                verify_media(item, stack, inventory=inventory)
                order = boot_order(item["boot_order"], item.get("boot_next", {}).get("medium"))
                if action == "consume-boot" and "boot_next" in item:
                    del item["boot_next"]
                    save(root, doc)
                return dict(machine=item, effective_boot_order=order, execution_available=False)

        if action == "configure" and args.rename is not None:
            item["name"] = profile_name(machines, args.rename, item["id"])
        if args.cpus is not None:
            item["cpus"] = args.cpus
        if args.ram_mib is not None:
            item["ram_mib"] = args.ram_mib
        resources(item["cpus"], item["ram_mib"])
        verify_media(item, stack, verify_iso=not (args.iso or args.eject), inventory=inventory)
        if args.iso:
            item["iso"] = optical(args.iso)
        elif args.eject:
            item["iso"] = None
        if args.detach_disk:
            item["disk"] = None
        attachment = args.disk
        reuse = None
        if args.disk_id is not None:
            attachment = Path(managed.lookup(doc, args.disk_id)["path"])
        if attachment and (not item["disk"] or Path(item["disk"]["path"]) != attachment.absolute()):
            stream, _, disk = open_disk(stack, attachment, inventory=inventory)
            if args.disk_id is not None and disk["uuid"] != args.disk_id:
                raise ValueError("managed disk identity changed")
            item["disk"] = disk
            if any(other["disk"] and other["disk"]["uuid"] == item["disk"]["uuid"]
                   for other in machines.values() if other["id"] != item["id"]):
                raise ValueError("disk already attached, detach or clone it first")
            if incoming is not None:
                fixed = args.fixed_mib is not None
                capacity = (args.fixed_mib if fixed else args.size_mib) * vdi.BLOCK
                if disk["format"] != ("fixed" if fixed else "dynamic") or disk["capacity_bytes"] != capacity:
                    raise ValueError("select a disk matching the plan format and capacity")
                if "target_id" in disk:
                    raise ValueError("cannot reuse a prepared installer target")
                stream.seek(0)
                reuse = dict(disk=disk, sha256=file_digest(stream, "sha256").hexdigest())
        if creating and args.diskless and not item["iso"]:
            raise ValueError("diskless profiles require --iso")
        new_disk = creating and not attachment and not args.diskless
        builder = None
        source_report = None
        if new_disk:
            fixed = args.fixed_mib is not None
            size = args.fixed_mib if fixed else args.size_mib
            if size is None:
                size = 65536
            allocated = size if fixed else 0
            if args.install_ms5 or args.recover_from or args.resume_from:
                allocated, builder, source_report = preset_disk(args, item, stack, inventory)
            item["disk"] = plan_disk(root, item["id"], size, fixed, allocated)
        order = [k for k in ("iso", "disk") if item[k]]
        first = args.boot_first or next((k for k in item["boot_order"] if k in order), None)
        order = boot_order(order, first)
        item["boot_order"] = order
        if action == "configure":
            if args.boot_next == "clear":
                item.pop("boot_next", None)
            elif args.boot_next:
                item["boot_next"] = boot_binding(item, args.boot_next)
            elif "boot_next" in item:
                medium = item["boot_next"]["medium"]
                if not item[medium] or boot_binding(item, medium) != item["boot_next"]:
                    del item["boot_next"]
        next_medium = args.boot_next if creating else item.get("boot_next", {}).get("medium")
        effective = boot_order(order, next_medium)
        if incoming is not None:
            binding = json.dumps([str(root), incoming, item["name"], reuse, item["iso"], order, next_medium, DEVICES],
                                 sort_keys=True)
            token = sha256(binding.encode()).hexdigest()
            if confirmation is None:
                return dict(saved=False, machine=item, source=incoming, reuse=reuse, confirmation=token,
                            next_medium=next_medium, effective_boot_order=effective)
            if confirmation != token:
                raise ValueError("profile or media changed, review the import again")
        if args.review:
            review = dict(saved=False, machine=item, next_medium=next_medium, effective_boot_order=effective)
            if source_report is not None:
                review["clone_source"] = source_report
            return review
        if new_disk:
            publish_disk(root, doc, item["disk"], builder)
        # A newly published VDI only now has its permanent UUID.
        if creating and next_medium:
            item["boot_next"] = boot_binding(item, next_medium)
        return save_profile(root, doc, item, new_disk)


def parser():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--root", type=Path, default=DEFAULT, help="private registry directory")
    actions = cli.add_subparsers(required=True, dest="action")
    actions.add_parser("list", help="show all saved profiles")
    clone = actions.add_parser("clone-profile", help="copy a stopped profile with an independent VDI")
    clone.add_argument("source", help="source profile name or ID")
    clone.add_argument("name", help="new profile name")
    clone.add_argument("--format", choices=("fixed", "dynamic"), help="default to the source disk format")
    clone.add_argument("--review", action="store_true", help="preview without saving")
    group = actions.add_parser("check-group", help="verify stopped machines and compare combined resource needs")
    group.add_argument("machines", nargs="+", metavar="MACHINE", help="registered machine name or ID")
    variables = actions.add_parser("firmware", help="list or access a stopped profile's test variables")
    variables.add_argument("name", help="machine name or ID")
    variables.add_argument("vendor", nargs="?", help="vendor UUID")
    variables.add_argument("variable", nargs="?", help="case-sensitive variable name")
    change = variables.add_mutually_exclusive_group()
    change.add_argument("--set", dest="value", help="store hexadecimal test bytes")
    change.add_argument("--delete", action="store_true", help="forget this variable")
    plans = actions.add_parser("guest-plans", help="list saved guest plans and check host resources")
    plans.add_argument("source", type=Path, help="standalone ms5linux VDI")
    plans.add_argument("--select", action="append", default=[], metavar="NAME",
                       help="include this exact guest plan name (repeat for a group, default all)")
    incoming = actions.add_parser("import-profile", help="review a plan from a stopped ms5linux guest")
    incoming.add_argument("source", type=Path, help="standalone ms5linux VDI")
    incoming.add_argument("name", help="guest profile filename")
    incoming.add_argument("--host-name", help="choose a different name for the new host profile")
    incoming.add_argument("--disk-id", help="reuse a matching detached fixed or dynamic VDI by UUID")
    incoming.add_argument("--iso", type=Path, help="select a read-only ISO for a live, fixed or dynamic plan")
    incoming.add_argument("--boot-first", choices=("disk", "iso"), help="prefer this attached medium")
    incoming.add_argument("--boot-next", choices=("disk", "iso"), help="prefer this medium for one handoff")
    incoming.add_argument("--confirm", help="create a stopped profile with the exact review token")
    actions.add_parser("disks", help="inspect disks created by this registry, including detached disks")
    compare = actions.add_parser("compare-disks", help="compare guest-visible sectors on two stopped managed VDIs")
    compare.add_argument("left", help="first managed disk UUID")
    compare.add_argument("right", help="second managed disk UUID")
    space = actions.add_parser("disk-space", help="compare VDI capacity, host allocation and growth")
    space.add_argument("uuid", help="disk UUID from disks")
    space.add_argument("--scan", action="store_true", help="read mapped blocks to size a dynamic clone")
    actions.add_parser("staging", help="list unregistered staging folders without opening VDI contents")
    salvage = actions.add_parser("salvage-disk", help="review a staged VDI for an independent detached copy")
    salvage.add_argument("folder", help="folder name from staging")
    salvage.add_argument("--confirm", help="copy the reviewed disk using its exact confirmation token")
    create = actions.add_parser("create-disk", help="create a detached managed VDI without a VM")
    create.add_argument("--size-mib", type=int, default=65536, help="virtual capacity, default 65536")
    clone = actions.add_parser("clone-disk", help="make an independent detached copy of a stopped VDI")
    source = clone.add_mutually_exclusive_group(required=True)
    source.add_argument("--disk", type=Path, help="source VDI path")
    source.add_argument("--disk-id", help="source UUID from disks")
    for action in (create, clone):
        action.add_argument("--format", choices=("fixed", "dynamic"),
                            help="default dynamic for creation, source format for clones")
        action.add_argument("--review", action="store_true", help="show allocation without saving")
    remove = actions.add_parser("delete-disk", help="review removal of an unreferenced managed VDI")
    remove.add_argument("uuid", help="disk UUID from disks")
    remove.add_argument("--confirm", help="permanently delete using the exact preview token")
    recover = actions.add_parser("recover-disk", help="review a managed disk's interrupted sector write")
    recover.add_argument("uuid", help="disk UUID from disks")
    recover.add_argument("--confirm", help="replay the write using the exact preview token")
    descriptions = dict(create="prepare a stopped machine with a disk or ISO only",
                        configure="change resources, attachments and boot order",
                        show="show saved settings without accessing the media",
                        check="verify available RAM and current media",
                        unregister="forget settings and preserve all media")
    descriptions["consume-boot"] = "verify and consume the next boot order without starting a VM"
    for action, description in descriptions.items():
        sub = actions.add_parser(action, help=description)
        sub.add_argument("name", help="display name" if action == "create" else "name or machine ID")
        if action not in ("create", "configure"):
            continue
        sub.add_argument("--cpus", type=int, help="virtual processors, default 2 at creation")
        sub.add_argument("--ram-mib", type=int, help="guest memory, default 4096 at creation")
        sub.add_argument("--boot-first", choices=("disk", "iso"))
        sub.add_argument("--review", action="store_true", help="preview without saving")
        disk = sub.add_mutually_exclusive_group()
        disk.add_argument("--disk", type=Path, help="attach an existing standalone VDI")
        disk.add_argument("--disk-id", help="reattach a disk UUID from disks")
        optical = sub.add_mutually_exclusive_group()
        optical.add_argument("--iso", type=Path, help="attach read-only ISO 9660 media")
        if action == "create":
            sub.add_argument("--boot-next", choices=("disk", "iso"), help="prefer this medium for one handoff")
            disk.add_argument("--diskless", action="store_true", help="boot only from --iso without a VDI")
            disk.add_argument("--install-ms5", action="store_true",
                              help="prepare a 64 GiB target and attach the built installer ISO")
            disk.add_argument("--resume-from", nargs=2, metavar=("VDI", "TARGET_ID"),
                              help="clone a matching interrupted installation with a new target ID")
            disk.add_argument("--recover-from", type=Path,
                              help="clone an installed 64 GiB VDI and attach the built recovery ISO")
            disk.add_argument("--size-mib", type=int, help="new dynamic disk, default 65536")
            disk.add_argument("--fixed-mib", type=int, help="write a fully allocated disk of this size")
            sub.set_defaults(detach_disk=False, eject=False)
        else:
            sub.add_argument("--rename", metavar="NEW_NAME", help="change the display name and keep the machine ID")
            sub.add_argument("--boot-next", choices=("disk", "iso", "clear"),
                             help="override boot priority for one verified handoff")
            disk.add_argument("--detach-disk", action="store_true")
            optical.add_argument("--eject", action="store_true")
    return cli


if __name__ == "__main__":
    cli = parser()
    try:
        print(json.dumps(run(cli.parse_args()), indent=2))
    except (ValueError, OSError, KeyError) as error:
        cli.error(str(error))
