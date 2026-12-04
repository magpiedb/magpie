#!/usr/bin/env python3
"""Are the packed `.idx` and `.pos` files of a store, unpacked, the files that the build before them wrote?

Usage: logical.py <plain store (schema 12)> <packed store (schema 13)>

A reader of the layout of its own (Python 3.14 `compression.zstd`; crates/core/docs/agent-storage.md, "Packed index
files"): for every packed file, every check of the layout, every block unpacked and checked, then the SHA-256 of the
logical bytes. The plain files of the other store are hashed as they are. Prints the multisets of hashes per index and
kind, and how many are equal. Hashes and counts only: no byte of a data set is printed.
"""
import collections
import hashlib
import json
import os
import struct
import sys
import zlib
from compression import zstd


def unpack(b):
    n = len(b)
    assert n >= 68 and b[:8] == b"MAGPIEPK" and b[-8:] == b"MAGPIEPE", "magic"
    t = b[n - 52:]
    assert zlib.crc32(t[:40]) == struct.unpack("<I", t[40:44])[0], "tail checksum"
    logical, blocks, data, table_crc, bsize, level, version = struct.unpack("<QQQIIiI", t[:40])
    assert version == 1 and struct.unpack("<II", b[8:16]) == (1, bsize), "version, block size"
    assert blocks == -(-logical // bsize) and 16 + data + 12 * blocks + 52 == n, "lengths"
    table = b[16 + data:16 + data + 12 * blocks]
    assert zlib.crc32(table) == table_crc, "table checksum"
    out, off = bytearray(), 16
    for i in range(blocks):
        kind, stored, crc = struct.unpack("<III", table[12 * i:12 * i + 12])
        size = min(bsize, logical - i * bsize)
        chunk = b[off:off + stored]
        if kind == 0:
            assert stored == size, f"block {i}: raw length"
            block = chunk
        else:
            assert kind == 1 and 0 < stored < size, f"block {i}: kind {kind}"
            block = zstd.decompress(chunk)
        assert len(block) == size and zlib.crc32(block) == crc, f"block {i}: checksum"
        out += block
        off += stored
    assert off == 16 + data, "blocks"
    return bytes(out)


def hashes(store, packed):
    out = {}
    for side, folder in (("spans", store), ("traces", os.path.join(store, "traces"))):
        for name in sorted(os.listdir(folder)):
            ext = name.rsplit(".", 1)[-1]
            if ext not in ("idx", "pos"):
                continue
            b = open(os.path.join(folder, name), "rb").read()
            logical = unpack(b) if packed else b
            out.setdefault(f"{side}.{ext}", []).append(hashlib.sha256(logical).hexdigest())
    return out


plain, packed = hashes(sys.argv[1], False), hashes(sys.argv[2], True)
report = {}
for key in sorted(set(plain) | set(packed)):
    a, b = collections.Counter(plain.get(key, [])), collections.Counter(packed.get(key, []))
    report[key] = {"plain_files": sum(a.values()), "packed_files": sum(b.values()), "equal_files": sum((a & b).values())}
print(json.dumps(report, indent=1))
