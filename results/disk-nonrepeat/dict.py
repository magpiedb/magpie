"""F71 (ANU-72), Experiment A, the dictionary arm: what a zstd dictionary trained on other trace-hours would save on
the doc store blocks of a store. OFFLINE: no codec is built; this shows the potential before anyone writes one.

Input: <work>/spans.docs and <work>/traces.docs from `disk::docs` (crates/core/src/disk.rs): the stored documents of
a store before compression, each with its trace number and hour. Those files hold the TEXT of the store: they stay in
/tmp and are deleted after the run. This script writes bytes and counts only, never a text and never a dictionary.

Method:
- A trace-hour (trace number, hour of the start) is TRAIN when the first byte of blake2b(number, hour) % 10 == 0
  (about 10% of the trace-hours), else TEST. A document of no trace is TEST. Train and test share no trace-hour.
- The dictionary is trained on TRAIN documents only (zstd's trainer, `zstandard.train_dictionary`; samples capped).
- TEST documents are put into blocks by Tantivy 0.27's rule (store/writer.rs `check_flush_block`: a block closes when
  its bytes + 8 x its documents pass the block size; a block is its documents, a u32 offset for each and a u32 count),
  segment by segment, in the order of the store. Each block is compressed with zstd at the level alone and with the
  dictionary; Tantivy adds 4 bytes (the length) to each block in both cases.
- Net saving = plain - (with the dictionary) - the dictionary bytes (stored once).

Usage: /tmp/magpie-dict-venv/bin/python -I dict.py <work dir> <out.json> <label> [span levels, default 9] [span dict sizes]
With the dict sizes given: only the span blocks of 1 MiB at those levels and sizes (no small blocks, no summaries).
"""
import hashlib
import json
import random
import struct
import sys
import time
from concurrent.futures import ThreadPoolExecutor

import zstandard as zstd

THREADS = 4  # other builders share the machine


def read_docs(path):
    """[[ (num, hour, bytes), ... ] per segment]"""
    segs, cur = [], []
    with open(path, "rb") as f:
        data = f.read()
    i = 0
    while i < len(data):
        (n,) = struct.unpack_from("<I", data, i)
        i += 4
        if n == 0xFFFFFFFF:
            segs.append(cur)
            cur = []
            continue
        num, hour = struct.unpack_from("<Qq", data, i)
        i += 16
        cur.append((num, hour, data[i : i + n]))
        i += n
    assert not cur, "a segment without its end mark"
    return segs


def is_train(num, hour):
    if num == 0xFFFFFFFFFFFFFFFF:
        return False
    return hashlib.blake2b(struct.pack("<Qq", num, hour), digest_size=8).digest()[0] % 10 == 0


def blocks(segs, block_bytes):
    """Tantivy's block rule over the documents of each segment."""
    out = []
    for seg in segs:
        docs, size = [], 0
        for d in seg:
            docs.append(d)
            size += len(d)
            if size + len(docs) * 8 > block_bytes:
                out.append(close(docs))
                docs, size = [], 0
        if docs:
            out.append(close(docs))
    return out


def close(docs):
    offs, pos = [], 0
    for d in docs:
        offs.append(pos)
        pos += len(d)
    return b"".join(docs) + struct.pack(f"<{len(offs)}I", *offs) + struct.pack("<I", len(docs))


def packed(blks, level, dict_data=None):
    def one(b):
        c = zstd.ZstdCompressor(level=level, dict_data=dict_data) if dict_data else zstd.ZstdCompressor(level=level)
        return len(c.compress(b)) + 4

    with ThreadPoolExecutor(THREADS) as ex:
        return sum(ex.map(one, blks, chunksize=16))


def train(samples, size, level):
    t0 = time.time()
    d = zstd.train_dictionary(size, samples, level=level, threads=THREADS)
    return zstd.ZstdCompressionDict(d.as_bytes()), len(d.as_bytes()), time.time() - t0


def arm(name, segs, arms, out):
    train_docs = [d for seg in segs for (num, hour, d) in seg if is_train(num, hour)]
    test_segs = [[d for (num, hour, d) in seg if not is_train(num, hour)] for seg in segs]
    keys = {(num, hour) for seg in segs for (num, hour, _) in seg}
    info = {
        "docs": sum(len(s) for s in segs),
        "doc_bytes": sum(len(d) for s in segs for (_, _, d) in s),
        "trace_hours": len(keys),
        "train_trace_hours": sum(1 for k in keys if is_train(*k)),
        "train_docs": len(train_docs),
        "train_doc_bytes": sum(map(len, train_docs)),
        "test_docs": sum(map(len, test_segs)),
        "test_doc_bytes": sum(len(d) for s in test_segs for d in s),
        "arms": [],
    }
    rnd = random.Random(71)
    for block_bytes, level, dict_sizes in arms:
        blks = blocks(test_segs, block_bytes)
        plain = packed(blks, level)
        row = {"block_bytes": block_bytes, "zstd_level": level, "test_blocks": len(blks), "test_block_bytes": sum(map(len, blks)), "plain_bytes": plain, "dicts": []}
        for size in dict_sizes:
            # zstd's advice: about 100 times the dictionary in samples; capped at 64 MB.
            cap = min(64 << 20, 100 * size)
            pool = train_docs[:]
            rnd.shuffle(pool)
            samples, total = [], 0
            for d in pool:
                if total >= cap:
                    break
                samples.append(d)
                total += len(d)
            cd, dict_bytes, secs = train(samples, size, level)
            with_dict = packed(blks, level, cd)
            net = plain - with_dict - dict_bytes
            row["dicts"].append({
                "dict_size_asked": size, "dict_bytes": dict_bytes, "train_samples": len(samples), "train_sample_bytes": total,
                "with_dict_bytes": with_dict, "net_saving_bytes": net, "net_saving_of_plain": net / plain,
            })
            print(json.dumps({"index": name, "block": block_bytes, "level": level, "dict": size, "plain": plain, "with": with_dict, "net": net, "of_plain": round(net / plain, 4)}), flush=True)
        info["arms"].append(row)
    out[name] = info


def main():
    work, out_path, label = sys.argv[1], sys.argv[2], sys.argv[3]
    span_levels = [int(x) for x in (sys.argv[4] if len(sys.argv) > 4 else "9").split(",")]
    out = {
        "what": "F71: zstd with a trained dictionary on the doc store blocks, offline (results/disk-nonrepeat/dict.py). Bytes and counts only. Train and test are disjoint trace-hours (about 1 in 10 trace-hours trains). Blocks of the TEST documents by Tantivy 0.27's rule; plain = zstd at the level alone; net = plain - with the dictionary - the dictionary bytes. python-zstandard bundles zstd 1.5.6; the store's Tantivy uses zstd 1.6.0 (zstd-sys 2.2.0): compare plain and with-dictionary inside this file, not with the .store files.",
        "label": label, "zstandard": zstd.__version__, "zstd_lib": ".".join(map(str, zstd.ZSTD_VERSION)),
    }
    only = [int(x) for x in sys.argv[5].split(",")] if len(sys.argv) > 5 else None
    spans = read_docs(f"{work}/spans.docs")
    arms = [(1 << 20, lvl, only or [16384, 65536, 112640, 262144, 1 << 20]) for lvl in span_levels]
    arm("spans", spans, arms if only else arms + [(65536, 9, [112640]), (16384, 9, [112640])], out)
    del spans
    if only:
        with open(out_path, "w") as f:
            json.dump(out, f, indent=1)
            f.write("\n")
        return
    traces = read_docs(f"{work}/traces.docs")
    arm("traces", traces, [(16384, 3, [16384, 65536, 112640, 262144])], out)
    with open(out_path, "w") as f:
        json.dump(out, f, indent=1)
        f.write("\n")


if __name__ == "__main__":
    main()
