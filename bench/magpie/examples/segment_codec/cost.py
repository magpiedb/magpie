"""Cost a scratch layout against a closed Magpie benchmark store. Python 3.14.

Run with the folder and a JSONL stream from the segment_codec example on stdin.
Count whole physical blocks exclusively assigned to a boundary field. Charge
mixed blocks, framing, and all term dictionary bytes to the existing store.
"""

import bisect
import collections
import json
import struct
import sys
import zlib
from pathlib import Path

from compression import zstd


def check(ok):
    if not ok:
        raise ValueError("inconsistent packed file or experiment")


def inspect(path, names):
    # v1 wrapper in packed.rs. Validate header, table, blocks and Tantivy footer.
    b = path.read_bytes()
    check(b[:16] == struct.pack("<8sII", b"MAGPIEPK", 1, 16384))
    n, count, total, crc, bs, level, version, tail_crc, magic = struct.unpack(
        "<QQQIIiII8s", b[-52:]
    )
    check(
        magic == b"MAGPIEPE"
        and version == 1
        and bs == 16384
        and level == 1
        and zlib.crc32(b[-52:-12]) == tail_crc
    )
    table = b[16 + total : -52]
    check(
        count == (n + bs - 1) // bs
        and len(table) == count * 12
        and zlib.crc32(table) == crc
    )
    at = 16
    sizes = []
    chunks = []
    for kind, size, c in struct.iter_unpack("<III", table):
        block = b[at : at + size]
        check(kind in (0, 1))
        raw = zstd.decompress(block) if kind else block
        check(len(raw) == min(bs, n - len(sizes) * bs) and zlib.crc32(raw) == c)
        at += size
        sizes.append(size)
        chunks.append(raw)
    check(at == 16 + total)
    logical = b"".join(chunks)
    del chunks
    flen, fmagic = struct.unpack_from("<II", logical, n - 8)
    end = n - 8 - flen
    check(
        fmagic == 1337
        and zlib.crc32(memoryview(logical)[:end])
        == json.loads(logical[end : n - 8])["crc"]
    )
    # Tantivy 0.27.0 directory/composite_file.rs. Keep blocks straddling fields separate.
    start = end - 4 - struct.unpack_from("<I", logical, end - 4)[0]
    i = start

    def vint():
        nonlocal i
        value = 0
        for shift in range(0, 70, 7):
            x = logical[i]
            i += 1
            value |= (x & 127) << shift
            if x & 128:
                return value
        raise ValueError("vint")

    offsets = []
    fields = []
    pos = 0
    for _ in range(vint()):
        pos += vint()
        fid = struct.unpack_from("<I", logical, i)[0]
        i += 4
        check(vint() == 0 and pos <= start)
        fields.append(names[fid])
        offsets.append(pos)
    check(i == end - 4 and offsets[0] == 0)
    offsets.append(start)
    fields.append("_footer")
    offsets.append(n)
    usage = collections.Counter(_wrapper=len(b) - total)
    for j, s in enumerate(sizes):
        k = bisect.bisect_right(offsets, j * bs) - 1
        key = fields[k] if min(n, (j + 1) * bs) <= offsets[k + 1] else "_mixed"
        usage[key] += s
    check(sum(usage.values()) == len(b))
    return usage


def measure(directory, rows):
    meta = json.loads((directory / "meta.json").read_bytes())
    fields = [x["name"] for x in meta["schema"]]
    live = {s["segment_id"].replace("-", ""): s["max_doc"] for s in meta["segments"]}
    check(live and len(live) == len(rows) and set(live) == {r["segment"] for r in rows})
    out = []
    for row in rows:
        sid = row["segment"]
        check(row["pool"]["docs"] == live[sid])
        parts = collections.Counter()
        for ext in ("idx", "pos"):
            parts.update(inspect(directory / (sid + "." + ext), fields))
        old = {
            "input": parts["x_in"],
            "output": parts["x_out"],
            "pool": (directory / (sid + ".store")).stat().st_size,
        }
        new = {
            k: row[k]["word_bytes"] + row[k]["use_bytes"] for k in ("input", "output")
        }
        new["pool"] = row["pool"]["bytes"]
        out.append({k: row[k] for k in old} | {"original": old, "proposed": new})
    return out


if __name__ == "__main__":
    segments = measure(Path(sys.argv[1]), [json.loads(line) for line in sys.stdin])
    print(json.dumps(segments))
