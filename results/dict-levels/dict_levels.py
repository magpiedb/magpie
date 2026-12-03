"""F73 (ANU-72): a zstd dictionary on the REAL doc store blocks of a store, at levels 3, 6 and 9. OFFLINE: no codec is
built; nothing of the store changes.

Input: a store (its span index `.store` files) and `<work>/spans.keys` from `disk::keys` (crates/core/src/disk.rs): the
trace number and hour of every document. The script walks each `.store` file as Tantivy 0.27 writes it:
  [blocks][skip index][doc store footer: u32 version, u64 offset of the skip index, u8 compressor id, 15 zero bytes]
  [Tantivy footer JSON][u32 its length][u32 1337]
and each block is a u32 LE length and one zstd frame (store/compression_zstd_block.rs). The blocks are unpacked as they
are: the real boundaries, also the short blocks that a merge stacked. A block is its documents, a u32 LE offset of each
and a u32 LE count (store/writer.rs).

Train and test share no trace-hour: every 10th real block (in the order of the segments) is a TRAIN block; the
trace-hours of its documents are TRAIN keys; every document with a TRAIN key is a training sample; a TEST block is a
real block with no document of a TRAIN key. A document of no trace (none in a span index) would be TEST.

For each level (3, 6, 9): the TEST blocks with zstd at the level alone, then with a dictionary of 128 KiB, 256 KiB and
1 MiB trained at that level (`zstandard.train_dictionary`, samples shuffled with a fixed seed, at most 100 times the
dictionary and 64 MB). Every block is unpacked again and compared with the original (a FAIL stops the run). The
dictionary is counted once. Speeds are CPU time of the compress and decompress calls only (per thread, summed): a
DIRECTION on a busy machine, not a result.

Output: bytes, counts and speeds only, never a text and never a dictionary (they stay in memory).
Usage: /tmp/magpie-dict-venv/bin/python -I dict_levels.py <store> <work> <parts.json> <out.json> <label>
"""
import hashlib
import json
import os
import random
import struct
import sys
import threading
import time
from concurrent.futures import ThreadPoolExecutor

import zstandard as zstd

THREADS = 4  # another builder shares the machine
# DICT_LEVELS=6,9 DICT_SIZES=262144,1048576: fewer arms (the run of real-swe-smith; level 9 alone is always run: it is the base).
LEVELS = tuple(sorted({int(x) for x in os.environ.get("DICT_LEVELS", "3,6,9").split(",")} | {9}))
SIZES = tuple(int(x) for x in os.environ.get("DICT_SIZES", "131072,262144,1048576").split(","))
CAP = 64 << 20
NONE = 0xFFFFFFFFFFFFFFFF


def keys(path):
    """{segment id: [(deleted, num, hour)]} in the order of the file."""
    data = open(path, "rb").read()
    out, i = {}, 0
    while i < len(data):
        n = data[i]
        seg = data[i + 1 : i + 1 + n].decode()
        (max_doc,) = struct.unpack_from("<I", data, i + 1 + n)
        i += 1 + n + 4
        out[seg] = list(struct.iter_unpack("<BQq", data[i : i + 17 * max_doc]))
        i += 17 * max_doc
    return out


def frame_size(buf, pos):
    """The bytes of the zstd frame that starts at pos (its header, then blocks of 3-byte headers)."""
    params = zstd.get_frame_parameters(buf[pos : pos + 18])
    p = pos + zstd.frame_header_size(buf[pos : pos + 18])
    while True:
        (h,) = struct.unpack_from("<I", buf[p : p + 3] + b"\0")
        last, kind, size = h & 1, (h >> 1) & 3, h >> 3
        p += 3 + (1 if kind == 1 else size)  # 1 = RLE: one byte
        if last:
            break
    return p - pos + (4 if params.has_checksum else 0)


def blocks_of(store_file):
    """[(stored bytes of the block, payload)] of one `.store` file, in order."""
    buf = open(store_file, "rb").read()
    footer_len, magic = struct.unpack_from("<II", buf, len(buf) - 8)
    assert magic == 1337, store_file
    body = buf[: len(buf) - 8 - footer_len]
    version, offset, kind = struct.unpack_from("<IQB", body, len(body) - 28)
    assert kind == 4, f"compressor id {kind}: not zstd"
    out, pos, dec = [], 0, zstd.ZstdDecompressor()
    while pos < offset:
        (raw,) = struct.unpack_from("<I", body, pos)
        n = frame_size(body, pos + 4)
        payload = dec.decompress(body[pos + 4 : pos + 4 + n], max_output_size=raw)
        assert len(payload) == raw
        out.append((4 + n, payload))
        pos += 4 + n
    assert pos == offset, (store_file, pos, offset)
    return out, offset


def docs_of(payload):
    (count,) = struct.unpack_from("<I", payload, len(payload) - 4)
    offs = list(struct.unpack_from(f"<{count}I", payload, len(payload) - 4 - 4 * count)) + [len(payload) - 4 - 4 * count]
    return [payload[offs[i] : offs[i + 1]] for i in range(count)]


def run(blks, make_c, make_d):
    """Pack every block (4 bytes of length each, as Tantivy), unpack and compare. Bytes, CPU seconds of each side."""
    local = threading.local()

    def one(b):
        if not hasattr(local, "c"):
            local.c, local.d = make_c(), make_d()
        t0 = time.thread_time()
        frame = local.c.compress(b)
        t1 = time.thread_time()
        back = local.d.decompress(frame, max_output_size=len(b))
        t2 = time.thread_time()
        if back != b:
            raise SystemExit("FAIL: a block did not come back the same")
        return len(frame) + 4, t1 - t0, t2 - t1

    t = time.time()
    with ThreadPoolExecutor(THREADS) as ex:
        rows = list(ex.map(one, blks, chunksize=8))
    return sum(r[0] for r in rows), sum(r[1] for r in rows), sum(r[2] for r in rows), time.time() - t


def main():
    store, work, parts_path, out_path, label = sys.argv[1:6]
    k = keys(os.path.join(work, "spans.keys"))
    parts = json.load(open(parts_path))
    real_span_store = sum(parts["tantivy"]["spans"]["stored_docs"].values())
    disk = parts["disk_bytes"]
    blocks, stored_real, region = [], 0, 0  # (stored bytes, payload, [keys])
    for seg, docs in k.items():
        bl, off = blocks_of(os.path.join(store, f"{seg}.store"))
        region += off
        d = 0
        for stored, payload in bl:
            ks = []
            for _ in docs_of(payload):
                deleted, num, hour = docs[d]
                ks.append((num, hour))
                d += 1
            blocks.append((stored, payload, ks))
            stored_real += stored
        assert d == len(docs), (seg, d, len(docs))
    deleted = sum(x[0] for docs in k.values() for x in docs)
    train_keys = {key for i, b in enumerate(blocks) if i % 10 == 0 for key in b[2] if key[0] != NONE}
    test = [b for b in blocks if not any(key in train_keys for key in b[2])]
    samples = [doc for _, payload, ks in blocks for doc, key in zip(docs_of(payload), ks) if key in train_keys]
    test_payloads = [b[1] for b in test]
    test_raw = sum(map(len, test_payloads))
    test_real = sum(b[0] for b in test)
    out = {
        "what": "F73: zstd with and without a trained dictionary on the REAL doc store blocks of the span index, levels 3, 6, 9 (results/dict-levels/dict_levels.py). Offline: no codec built. Bytes, counts, speeds only. Train = trace-hours of every 10th real block; test = real blocks with no train trace-hour. stored = zstd frame + 4 bytes per block (as Tantivy). net = plain at the level - with the dictionary - the dictionary. implied whole store = the store - its span doc store + the span doc store x (arm / plain level 9 on the test blocks) + the dictionary. Speeds: MB (10^6 bytes) of block payload per CPU second of the compress (or decompress) calls only, summed over 4 threads; another builder ran on the machine: DIRECTION ONLY.",
        "label": label, "zstandard": zstd.__version__, "zstd_lib": ".".join(map(str, zstd.ZSTD_VERSION)),
        "store_disk_bytes": disk, "span_doc_store_bytes": real_span_store,
        "blocks": len(blocks), "block_region_bytes": region, "blocks_stored_bytes": stored_real,
        "blocks_payload_bytes": sum(len(b[1]) for b in blocks), "docs": sum(len(b[2]) for b in blocks), "deleted_docs": deleted,
        "trace_hours": len({key for b in blocks for key in b[2]}), "train_trace_hours": len(train_keys),
        "train_samples": len(samples), "train_sample_bytes": sum(map(len, samples)),
        "test_blocks": len(test), "test_payload_bytes": test_raw, "test_stored_bytes_as_in_the_store": test_real,
        "test_blocks_sha256": hashlib.sha256(b"".join(hashlib.sha256(p).digest() for p in test_payloads)).hexdigest(),
        "arms": [],
    }
    assert stored_real == region
    print(json.dumps({k2: v for k2, v in out.items() if k2 not in ("what", "arms")}), flush=True)
    plain9 = None
    for level in LEVELS:
        b, c, d, wall = run(test_payloads, lambda: zstd.ZstdCompressor(level=level), lambda: zstd.ZstdDecompressor())
        if level == 9:
            plain9 = b
        arm = {"zstd_level": level, "dict_bytes": 0, "test_bytes": b, "compress_cpu_s": c, "decompress_cpu_s": d, "wall_s": wall,
               "compress_mb_per_cpu_s": test_raw / 1e6 / c, "decompress_mb_per_cpu_s": test_raw / 1e6 / d}
        out["arms"].append(arm)
        print(json.dumps(arm), flush=True)
        for size in SIZES:
            rnd = random.Random(73 + size)
            pool = samples[:]
            rnd.shuffle(pool)
            pick, total = [], 0
            for s in pool:
                if total >= min(CAP, 100 * size):
                    break
                pick.append(s)
                total += len(s)
            t = time.time()
            trained = zstd.train_dictionary(size, pick, level=level, threads=THREADS)
            train_s = time.time() - t
            raw = trained.as_bytes()
            cd = zstd.ZstdCompressionDict(raw)
            cd.precompute_compress(level=level)
            b2, c2, d2, wall2 = run(test_payloads, lambda: zstd.ZstdCompressor(level=level, dict_data=cd), lambda: zstd.ZstdDecompressor(dict_data=cd))
            arm = {"zstd_level": level, "dict_size_asked": size, "dict_bytes": len(raw), "train_samples": len(pick), "train_sample_bytes": total,
                   "train_wall_s": train_s, "test_bytes": b2, "plain_test_bytes_same_level": b,
                   "net_saving_bytes_vs_same_level": b - b2 - len(raw), "net_saving_of_plain_same_level": (b - b2 - len(raw)) / b,
                   "compress_cpu_s": c2, "decompress_cpu_s": d2, "wall_s": wall2,
                   "compress_mb_per_cpu_s": test_raw / 1e6 / c2, "decompress_mb_per_cpu_s": test_raw / 1e6 / d2}
            out["arms"].append(arm)
            print(json.dumps({x: arm[x] for x in ("zstd_level", "dict_size_asked", "test_bytes", "net_saving_of_plain_same_level", "compress_mb_per_cpu_s", "train_wall_s")}), flush=True)
    for arm in out["arms"]:
        implied_span = real_span_store * arm["test_bytes"] / plain9 + arm["dict_bytes"]
        arm["net_saving_of_plain_level9"] = (plain9 - arm["test_bytes"] - arm["dict_bytes"]) / plain9
        arm["implied_span_doc_store_bytes"] = round(implied_span)
        arm["implied_whole_store_bytes"] = round(disk - real_span_store + implied_span)
        arm["implied_whole_store_saving_bytes"] = round(real_span_store - implied_span)
        arm["implied_whole_store_saving_of_store"] = (real_span_store - implied_span) / disk
    out["plain_level9_test_bytes"] = plain9
    out["plain_level9_vs_the_store"] = plain9 / test_real  # python-zstandard 1.5.6 against the store's zstd 1.6.0 on the same blocks
    json.dump(out, open(out_path, "w"), indent=1)
    open(out_path, "a").write("\n")


if __name__ == "__main__":
    main()
