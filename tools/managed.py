"""Manager-owned VDI inventory and confirmed removal under the registry lock."""
from contextlib import contextmanager
from hashlib import file_digest, sha256
import json
import os
from pathlib import Path
import stat
from uuid import UUID, uuid4

import vdi


PREFIX = "ms5-managed-"


def identity(info):
    return [info.st_dev, info.st_ino]


def validate(root, doc):
    records = doc.setdefault("managed_disks", {})
    if not isinstance(records, dict):
        raise ValueError("invalid disk inventory")
    for key, record in records.items():
        path = Path(record["path"])
        owner = UUID(path.stem.removeprefix(PREFIX))
        if (str(UUID(key)) != key or record["uuid"] != key or path.parent != root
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


def reconcile(doc):
    """Resolve a recorded interruption under the registry lock, without touching disk data."""
    if "pending_disk" not in doc:
        return False
    pending = doc["pending_disk"]
    if (not isinstance(pending, dict) or set(pending) != {"action", "uuid"}
            or pending["action"] not in ("create", "remove") or not isinstance(pending["uuid"], str)):
        raise ValueError("invalid pending disk operation")
    key = pending["uuid"]
    record = lookup(doc, key)
    if any(references(doc, record)):
        raise ValueError("pending disk is referenced, inspect registry")
    try:
        current = Path(record["path"]).lstat()
    except FileNotFoundError:
        # Publication never happened, or confirmed removal already finished.
        del doc["managed_disks"][key]
    else:
        # Do not claim a different file that raced a no-overwrite publication.
        # For removal preserve the original record so a replacement remains
        # visible as unavailable. Never replay a delete on restart.
        if pending["action"] == "create" and identity(current) != record["file_id"]:
            del doc["managed_disks"][key]
    del doc["pending_disk"]
    return True


def inventory(doc):
    result = []
    for record in doc["managed_disks"].values():
        path = Path(record["path"])
        entry = dict(path=str(path), uuid=record["uuid"], format=record["format"],
                     capacity_bytes=record["capacity_bytes"], attached_to=list(references(doc, record)))
        try:
            with vdi.locked(path) as stream:
                info = vdi.parse(stream).info()
                verify(record, info, os.fstat(stream.fileno()))
                entry.update(info, status="available")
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
        stream.seek(0)
        review = dict(path=str(path), **info)
        digest = file_digest(stream, "sha256").hexdigest()
        binding = json.dumps([review, record["file_id"], stats.st_mtime_ns, digest,
                              record.get("confirmation_epoch")], sort_keys=True)
        token = sha256(binding.encode()).hexdigest()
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
