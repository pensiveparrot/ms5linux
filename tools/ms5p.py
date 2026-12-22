"""Independent MS5P v1 framing reference for host tests. No transport or decryption."""
from dataclasses import dataclass
from struct import Struct

HEADER = Struct("!4sBBHI16sBBHHI")
PREFIX = Struct("!I")


def check_length(length, limit):
    if not 1 <= limit <= 1024 or not 0 <= length <= limit:
        raise ValueError("payload exceeds negotiated limits")


@dataclass(frozen=True)
class Frame:
    kind: int
    message_id: bytes
    hops: int
    priority: int
    index: int
    count: int
    lifetime: int
    payload: bytes

    def encode(self, limit=1024, *, serial=False):
        check_length(len(self.payload), limit)
        if not isinstance(self.message_id, bytes) or len(self.message_id) != 16:
            raise ValueError("expected a 16-byte message ID")
        check_fields(self.kind, self.hops, self.priority, self.index, self.count, self.lifetime)
        data = HEADER.pack(b"MS5P", 1, self.kind, 0, len(self.payload), self.message_id,
                           self.hops, self.priority, self.index, self.count, self.lifetime)
        return (PREFIX.pack(len(data) + len(self.payload)) if serial else b"") + data + self.payload


def data_frames(payload, message_id, hops, priority, lifetime, limit=1024):
    """Split one new local DATA object before any queue or link operation."""
    if not isinstance(payload, bytes) or not isinstance(message_id, bytes) or len(message_id) != 16:
        raise ValueError("expected payload bytes and a 16-byte message ID")
    if any(type(n) is not int for n in (limit, hops, priority, lifetime)) or hops == 0:
        raise ValueError("expected integer limits and at least one hop")
    check_length(0, limit)
    count = max(1, (len(payload) + limit - 1) // limit)
    check_fields(4, hops, priority, 0, count, lifetime)
    return tuple(Frame(4, message_id, hops, priority, i, count, lifetime,
                       payload[i*limit:(i+1)*limit]) for i in range(count))


def check_fields(kind, hops, priority, index, count, lifetime):
    if not 1 <= kind <= 8 or not 0 <= hops <= 8 or not 0 <= priority <= 255:
        raise ValueError("invalid type, hop budget or priority")
    if not 0 <= index < count <= 256 or not 1 <= lifetime <= 86400:
        raise ValueError("invalid fragment or lifetime")


def header(raw, length):
    magic, version, kind, flags, size, mid, hops, priority, index, count, lifetime = HEADER.unpack(raw)
    if magic != b"MS5P" or version != 1 or flags or size != length:
        raise ValueError("invalid MS5P header")
    check_fields(kind, hops, priority, index, count, lifetime)
    return kind, mid, hops, priority, index, count, lifetime


def decode(data, limit=1024):
    length = len(data) - HEADER.size
    check_length(length, limit)
    return Frame(*header(data[:HEADER.size], length), data[HEADER.size:])


def read_exact(stream, length):
    data = bytearray()
    while len(data) < length:
        chunk = stream.read(length - len(data))
        if not chunk:
            raise EOFError("incomplete MS5P record")
        data.extend(chunk)
    return bytes(data)


def read_serial(stream, limit=1024):
    """Read one record from a blocking binary stream. Discard stream on error."""
    size, = PREFIX.unpack(read_exact(stream, PREFIX.size))
    length = size - HEADER.size
    check_length(length, limit)
    fields = header(read_exact(stream, HEADER.size), length)
    return Frame(*fields, read_exact(stream, length))
