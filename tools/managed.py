"""Manager-owned VDI inventory and confirmed removal under the registry lock."""
from contextlib import contextmanager
from hashlib import file_digest, sha256
import json
import os
from pathlib import Path
import re
import stat
from uuid import UUID, uuid4

import vdi


PREFIX = "ms5-managed-"
STAGE_PREFIX = ".ms5-stage-"


def stage_directory(root, name):
    if not isinstance(name, str) or not re.fullmatch(re.escape(STAGE_PREFIX) + r"[a-z0-9_-]{8,64}", name):
        raise ValueError("invalid staging directory")
    directory = root/name
    if directory.is_symlink() or directory.is_junction():
        raise ValueError("redirected staging directory")
    return directory


def identity(info):
    return [info.st_dev, info.st_ino]


def candidate(root, folder):
    """Require a final name, even if the publisher died during scratch cleanup."""
    directory = stage_directory(root, folder)
    files = directory.iterdir()
    first, second = next(files, None), next(files, None)
    if first is None or next(files, None) is not None:
        raise ValueError("expected one completed staged VDI")
    path, scratch = (first, second) if first.name.startswith(PREFIX) else (second, first)
    if path is None or not path.name.startswith(PREFIX):
        raise ValueError("expected one completed staged VDI")
    owner = UUID(path.stem.removeprefix(PREFIX))
    stats = path.lstat()
    if path.name != f"{PREFIX}{owner}.vdi" or not stat.S_ISREG(stats.st_mode):
        raise ValueError("expected a regular staged VDI")
    cleanup = {}
    if scratch is not None:
        if (not re.fullmatch(r"\.ms5-vdi-[a-z0-9_-]{8,64}", scratch.name)
                or scratch.is_symlink() or scratch.is_junction() or not scratch.is_dir()):
            raise ValueError("unexpected staging entry")
        entries = scratch.iterdir()
        temp = next(entries, None)
        cleanup["scratch_folder"] = scratch.name
        if temp is not None:
            if (temp.name != "disk.tmp" or next(entries, None) is not None
                    or not os.path.samestat(stats, temp.lstat())):
                raise ValueError("unexpected scratch contents")
            cleanup["scratch_link"] = True
    if stats.st_nlink != (2 if cleanup.get("scratch_link") else 1):
        raise ValueError("staged disk has unexpected aliases")
    return path, cleanup


def staging(root, doc):
    """List names only. Never open disk data during discovery."""
    registered = {record.get("recovered_folder") for record in doc["managed_disks"].values()}
    result = []
    for directory in sorted(root.glob(STAGE_PREFIX + "*")):
        if directory.name in registered:
            continue
        try:
            path, cleanup = candidate(root, directory.name)
            result.append(dict(folder=directory.name, status="unverified", path=str(path), **cleanup))
        except (OSError, ValueError) as error:
            result.append(dict(folder=directory.name, status="unavailable", error=str(error)))
    return result


def validate(root, doc):
    records = doc.setdefault("managed_disks", {})
    if not isinstance(records, dict):
        raise ValueError("invalid disk inventory")
    for key, record in records.items():
        path = Path(record["path"])
        owner = UUID(path.stem.removeprefix(PREFIX))
        parent = stage_directory(root, record["recovered_folder"]) if "recovered_folder" in record else root
        if (str(UUID(key)) != key or record["uuid"] != key or path.parent != parent
                or path.name != f"{PREFIX}{owner}.vdi"
                or record["format"] not in ("dynamic", "fixed")
                or type(record["capacity_bytes"]) is not int
                or not isinstance(record["file_id"], list) or len(record["file_id"]) != 2
                or any(type(n) is not int for n in record["file_id"])):
            raise ValueError("invalid managed disk record")


def lookup(doc, key):
    record = doc["managed_disks"].get(key)
    if record is None:
        raise ValueError("select a manager-owned disk UUID from disks")
    return record


def references(doc, record):
    for item in doc["machines"].values():
        for kind in ("disk", "iso"):
            media = item[kind]
            if media and (media.get("uuid") == record["uuid"]
                          or Path(media["path"]) == Path(record["path"])):
                yield item["name"]


def recover_stage(record, pending):
    """Adopt only the recorded, verified file. No search, move or second copy."""
    target = Path(record["path"])
    folder = stage_directory(target.parent, pending["folder"])
    path = folder/target.name
    try:
        with vdi.locked(path) as stream:
            stats = os.fstat(stream.fileno())
            if stats.st_nlink != 1:
                raise ValueError("staged disk has other links")
            verify(record, vdi.parse(stream).info(), stats)
            stream.seek(0)
            if file_digest(stream, "sha256").hexdigest() != pending["sha256"]:
                raise ValueError("staged disk contents changed, preserve for inspection")
    except FileNotFoundError:
        return False
    record.update(path=str(path), recovered_folder=folder.name)
    return True


def reconcile(doc):
    """Resolve a recorded interruption under the registry lock, without touching disk data."""
    if "pending_disk" not in doc:
        return False
    pending = doc["pending_disk"]
    if (not isinstance(pending, dict) or not {"action", "uuid"} <= pending.keys()
            or pending["action"] not in ("create", "remove") or not isinstance(pending["uuid"], str)):
        raise ValueError("invalid pending disk operation")
    key = pending["uuid"]
    record = lookup(doc, key)
    staged = set(pending) == {"action", "uuid", "folder", "sha256"}
    if staged:
        if (pending["action"] != "create" or "recovered_folder" in record
                or not isinstance(pending["sha256"], str)
                or not re.fullmatch("[0-9a-f]{64}", pending["sha256"])):
            raise ValueError("invalid staging record")
        stage_directory(Path(record["path"]).parent, pending["folder"])
    elif set(pending) != {"action", "uuid"}:
        raise ValueError("invalid pending disk operation")
    if any(references(doc, record)):
        raise ValueError("pending disk is referenced, inspect registry")
    try:
        current = identity(Path(record["path"]).lstat())
    except FileNotFoundError:
        current = None
    if pending["action"] == "create":
        if current != record["file_id"] and not (staged and recover_stage(record, pending)):
            del doc["managed_disks"][key]
    elif current is None:
        # A surviving replacement remains unavailable. Never replay removal.
        del doc["managed_disks"][key]
    del doc["pending_disk"]
    return True


def inspect_locked(record, stream, stats):
    """Report an interrupted write only after checking the original disk identity."""
    raw, length = vdi.metadata(stream)
    pending = vdi.pending(raw, length)
    image = pending[0] if pending else vdi.validate(raw, length)
    info = image.info()
    verify(record, info, stats)
    if pending:
        info.update(pending_sector=pending[1], file_bytes=length, recovery_required=True)
    return info


def host_allocation(stream):
    """Query the locked file, keeping an unknown allocation distinct from zero."""
    if os.name != "nt":
        blocks = getattr(os.fstat(stream.fileno()), "st_blocks", None)
        return None if blocks is None else blocks * 512

    import ctypes
    import msvcrt
    from ctypes import wintypes as w

    class FileStandardInfo(ctypes.Structure):
        _fields_ = [("allocation", ctypes.c_int64), ("end", ctypes.c_int64),
                    ("links", w.DWORD), ("deleting", w.BYTE), ("directory", w.BYTE)]

    info = FileStandardInfo()
    query = ctypes.WinDLL("kernel32").GetFileInformationByHandleEx
    query.argtypes = (w.HANDLE, ctypes.c_int, w.LPVOID, w.DWORD)
    query.restype = w.BOOL
    handle = msvcrt.get_osfhandle(stream.fileno())
    if query(handle, 1, ctypes.byref(info), ctypes.sizeof(info)):  # FileStandardInfo
        return info.allocation
    return None


def inventory(doc):
    result = []
    for record in doc["managed_disks"].values():
        path = Path(record["path"])
        entry = dict(path=str(path), uuid=record["uuid"], format=record["format"],
                     capacity_bytes=record["capacity_bytes"], attached_to=list(references(doc, record)))
        if "recovered_folder" in record:
            entry["recovered_from_staging"] = True
        try:
            with vdi.locked(path) as stream:
                info = inspect_locked(record, stream, os.fstat(stream.fileno()))
                entry["host_allocated_bytes"] = host_allocation(stream)
                entry.update(info, status="recovery_required" if info.get("recovery_required") else "available")
        except (OSError, ValueError) as error:
            entry.update(status="unavailable", error=str(error))
        result.append(entry)
    return result


def verify(record, info, stats):
    if (identity(stats) != record["file_id"]
            or any(record[k] != info[k] for k in ("uuid", "capacity_bytes", "format"))):
        raise ValueError("managed disk identity or geometry changed")


@contextmanager
def exclusive_delete_handle(path):
    # Never unlock and then unlink by filename. Windows marks the exact
    # validated handle for removal when it closes.
    if os.name != "nt":
        raise ValueError("confirmed disk deletion requires the Windows test host")
    import ctypes
    import msvcrt
    from ctypes import wintypes as w

    vdi.check_path(path)
    before = path.lstat()
    if not stat.S_ISREG(before.st_mode):
        raise ValueError("expected a regular managed disk")
    api = ctypes.WinDLL("kernel32", use_last_error=True)
    create = api.CreateFileW
    create.argtypes = (w.LPCWSTR, w.DWORD, w.DWORD, w.LPVOID, w.DWORD, w.DWORD, w.HANDLE)
    create.restype = w.HANDLE
    # GENERIC_READ | DELETE, deny sharing, OPEN_EXISTING, OPEN_REPARSE_POINT.
    handle = create(str(path), 0x80010000, 0, None, 3, 0x200000, None)
    if handle == w.HANDLE(-1).value:
        raise ctypes.WinError(ctypes.get_last_error())
    try:
        fd = msvcrt.open_osfhandle(handle, os.O_RDONLY | os.O_BINARY)
    except OSError:
        api.CloseHandle(w.HANDLE(handle))
        raise
    with os.fdopen(fd, "rb") as stream:
        if not os.path.samestat(before, os.fstat(fd)):
            raise ValueError("disk identity changed while opening")

        def dispose():
            setter = api.SetFileInformationByHandle
            setter.argtypes = (w.HANDLE, ctypes.c_int, w.LPVOID, w.DWORD)
            setter.restype = w.BOOL
            disposition = w.BOOL(True)
            if not setter(handle, 4, ctypes.byref(disposition), ctypes.sizeof(disposition)):
                raise ctypes.WinError(ctypes.get_last_error())

        yield stream, dispose


def review_token(stream, record, stats, review):
    stream.seek(0)
    digest = file_digest(stream, "sha256").hexdigest()
    binding = json.dumps([review, record["file_id"], stats.st_mtime_ns, digest,
                          record.get("confirmation_epoch")], sort_keys=True)
    return sha256(binding.encode()).hexdigest()


def recover(doc, key, confirmation):
    record = lookup(doc, key)
    path = Path(record["path"])
    with vdi.locked(path, writable=confirmation is not None) as stream:
        stats = os.fstat(stream.fileno())
        if stats.st_nlink != 1:
            raise ValueError("disk has other hard links")
        info = inspect_locked(record, stream, stats)
        if not info.get("recovery_required"):
            if confirmation is not None:
                raise ValueError("no pending write to confirm")
            return dict(recovered=False, disk=dict(path=str(path), **info))
        review = dict(path=str(path), attached_to=list(references(doc, record)), **info)
        token = review_token(stream, record, stats, ["recover-disk", review])
        if confirmation is None:
            return dict(recovered=False, disk=review, confirmation=token)
        if confirmation != token:
            raise ValueError("confirmation mismatch or disk changed, review again")
        result = vdi.replay(stream).info()
        verify(record, result, os.fstat(stream.fileno()))
        return dict(recovered=True, sector=info["pending_sector"], disk=dict(path=str(path), **result))


def remove(doc, key, confirmation, persist):
    record = lookup(doc, key)
    if any(references(doc, record)):
        raise ValueError("disk still referenced by a machine")
    path = Path(record["path"])
    with exclusive_delete_handle(path) as (stream, dispose):
        stats = os.fstat(stream.fileno())
        if stats.st_nlink != 1:
            raise ValueError("disk has other hard links")
        info = vdi.parse(stream).info()
        verify(record, info, stats)
        review = dict(path=str(path), **info)
        token = review_token(stream, record, stats, review)
        if confirmation is None:
            return dict(deleted=False, disk=review, confirmation=token)
        if confirmation != token:
            raise ValueError("confirmation mismatch or disk changed, review again")
        # Consume this preview before disposition. A surviving file requires
        # fresh confirmation, even when the process dies before close.
        record["confirmation_epoch"] = uuid4().hex
        persist(dict(doc, pending_disk=dict(action="remove", uuid=key)))
        dispose()
    del doc["managed_disks"][key]
    try:
        persist(doc)
    except OSError as error:
        raise OSError("disk deleted, reopen the registry to reconcile its inventory") from error
    return dict(deleted=True, disk=review)
