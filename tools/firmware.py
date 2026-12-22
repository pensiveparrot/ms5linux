"""Bounded, nonvolatile test variables for stopped VM profiles. No host firmware access."""
import re
from uuid import UUID

MAX_VARIABLES = 64
MAX_VALUE = 4096
MAX_BYTES = 32768


def key_for(vendor, name):
    guid = UUID(vendor)
    if not guid.int or str(guid) != vendor.lower():
        raise ValueError("expected a nonzero vendor UUID with hyphens")
    if not re.fullmatch(r"[A-Za-z0-9_.-]{1,64}", name):
        raise ValueError("use 1 to 64 ASCII letters, digits, dots, underscores or hyphens")
    return f"{guid}:{name}"


def usage(variables):
    if not isinstance(variables, dict) or len(variables) > MAX_VARIABLES:
        raise ValueError("invalid firmware store or variable count exceeded")
    used = 0
    for key, value in variables.items():
        vendor, _, name = key.partition(":")
        if key_for(vendor, name) != key:
            raise ValueError("invalid firmware variable key")
        if (not isinstance(value, str) or not 2 <= len(value) <= MAX_VALUE * 2
                or len(value) % 2 or not re.fullmatch("[0-9a-f]+", value)):
            raise ValueError(f"expected 1 to {MAX_VALUE} bytes of hexadecimal firmware data")
        used += len(value) // 2
    if used > MAX_BYTES:
        raise ValueError("firmware data quota exceeded")
    return used


def validate(doc):
    stores = doc.get("firmware", {})
    if not isinstance(stores, dict) or stores.keys() - doc["machines"].keys():
        raise ValueError("invalid firmware store owner")
    for variables in stores.values():
        usage(variables)


def access(doc, owner, args):
    """Return metadata unless a single value was explicitly requested."""
    variables = doc.get("firmware", {}).get(owner, {}).copy()
    if args.vendor is None and args.variable is None and args.value is None and not args.delete:
        return dict(machine=owner, used_bytes=usage(variables), capacity_bytes=MAX_BYTES,
                    variables=[dict(key=k, size_bytes=len(v)//2) for k, v in sorted(variables.items())])
    if args.vendor is None or args.variable is None:
        raise ValueError("supply both vendor UUID and variable name")
    key = key_for(args.vendor, args.variable)
    if args.value is not None:
        variables[key] = args.value.lower()
    elif key not in variables:
        raise ValueError("firmware variable absent")
    elif args.delete:
        del variables[key]
    else:
        return dict(machine=owner, key=key, value=variables[key])
    used = usage(variables)
    if variables:
        doc.setdefault("firmware", {})[owner] = variables
    else:
        del doc["firmware"][owner]
    return dict(machine=owner, key=key, deleted=args.delete, used_bytes=used)
