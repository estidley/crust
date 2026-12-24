"""Turns the raw profiles that rustc's `-Cprofile-generate` programs write into text.

`llvm-profdata` only reads raw profiles of its own LLVM version, but text from any version. This
way, whichever one is installed can be used, and it doesn't have to be the one rustc comes with.

    python raw_to_text.py out.proftext some.profraw more.profraw ...

Reads version 10 of the raw format (LLVM 19 to 22), as described in `InstrProfData.inc`.
"""

import hashlib
import struct
import sys
import zlib
from pathlib import Path

MAGIC = 0xFF6C70726F667281
VERSION = 10
IR_LEVEL, ENTRY_FIRST = 1 << 56, 1 << 58
HEADER = struct.Struct("<16Q")
# Name, hash, counters, bitmap, function, values, count of counters, value sites, bitmap bytes.
RECORD = struct.Struct("<QQQQQQI3H2xI")


def names_in(data):
    """The names of functions by the first half of their MD5 sums."""
    at, names = 0, {}

    def number():
        nonlocal at
        value = shift = 0
        while True:
            byte = data[at]
            at += 1
            value |= (byte & 0x7F) << shift
            shift += 7
            if byte < 0x80:
                return value

    while at < len(data):
        if data[at] == 0:
            at += 1
            continue
        whole, packed = number(), number()
        text = data[at : at + (packed or whole)]
        at += packed or whole
        for name in (zlib.decompress(text) if packed else text).split(b"\1"):
            names[struct.unpack("<Q", hashlib.md5(name).digest()[:8])[0]] = name
    return names


def read(path):
    """Yields the name, hash and counters of each function that ran, and gives the flags."""
    data = Path(path).read_bytes()
    head = HEADER.unpack_from(data)
    magic, version, ids, count, before, counters, after, bitmap, after_bitmap, names_size = head[:10]
    counters_delta = head[10]
    if magic != MAGIC or version & 0xFFFFFFFF != VERSION:
        sys.exit(f"{path}: not version {VERSION} of the raw format")
    records = HEADER.size + ids
    values = records + count * RECORD.size + before
    names = values + counters * 8 + after + bitmap + after_bitmap
    names = names_in(data[names : names + names_size])
    functions = []
    for i in range(count):
        ref, func_hash, pointer, _, _, _, length, *_ = RECORD.unpack_from(data, records + i * RECORD.size)
        if ref not in names or not length:
            continue
        # Pointers count from their own record.
        start = (pointer - counters_delta + i * RECORD.size) & (2**64 - 1)
        if start + length * 8 > counters * 8:
            sys.exit(f"{path}: a function's counters are outside of the file")
        found = struct.unpack_from(f"<{length}Q", data, values + start)
        if any(found):
            functions.append((names[ref], func_hash, found))
    return version, functions


def main(out, paths):
    total, flags = {}, 0
    for path in paths:
        flags, functions = read(path)
        for name, func_hash, found in functions:
            known = total.setdefault((name, func_hash), [0] * len(found))
            total[name, func_hash] = [a + b for a, b in zip(known, found)]
    with open(out, "wb") as file:
        if flags & IR_LEVEL:
            file.write(b":ir\n")
        if flags & ENTRY_FIRST:
            file.write(b":entry_first\n")
        for (name, func_hash), found in total.items():
            lines = [str(func_hash), str(len(found)), *map(str, found)]
            file.write(name + b"\n" + "\n".join(lines).encode() + b"\n\n")
    print(f"{len(total)} functions from {len(paths)} files")


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2:])
