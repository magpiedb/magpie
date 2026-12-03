"""F73: does the way a dictionary is loaded change the bytes? The same TEST blocks of dict_levels.py (real blocks, the
same split and the same training samples), packed with a dictionary loaded two ways: (a) a precomputed dictionary
(`precompute_compress(level)`: one CDict, as a codec would keep it; dict_levels.py) and (b) the raw dictionary given to
a new compressor for each block (F71's dict.py). Bytes only. Usage: python -I load_probe.py <store> <work> <out.json>"""
import json
import os
import random
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import zstandard as zstd

import dict_levels as L

store, work, out_path = sys.argv[1:4]
k = L.keys(os.path.join(work, "spans.keys"))
blocks = []
for seg, docs in k.items():
    bl, _ = L.blocks_of(os.path.join(store, f"{seg}.store"))
    d = 0
    for stored, payload in bl:
        n = len(L.docs_of(payload))
        blocks.append((payload, [(x[1], x[2]) for x in docs[d : d + n]]))
        d += n
train_keys = {key for i, b in enumerate(blocks) if i % 10 == 0 for key in b[1] if key[0] != L.NONE}
test = [p for p, ks in blocks if not any(key in train_keys for key in ks)]
samples = [doc for p, ks in blocks for doc, key in zip(L.docs_of(p), ks) if key in train_keys]
rows = []
for level in (3, 9):
    plain = sum(len(zstd.ZstdCompressor(level=level).compress(b)) + 4 for b in test)
    for size in (131072, 1048576):
        pool = samples[:]
        random.Random(73 + size).shuffle(pool)
        pick, total = [], 0
        for s in pool:
            if total >= min(L.CAP, 100 * size):
                break
            pick.append(s)
            total += len(s)
        raw = zstd.train_dictionary(size, pick, level=level, threads=L.THREADS).as_bytes()
        pre = zstd.ZstdCompressionDict(raw)
        pre.precompute_compress(level=level)
        c = zstd.ZstdCompressor(level=level, dict_data=pre)
        a = sum(len(c.compress(b)) + 4 for b in test)
        b_ = sum(len(zstd.ZstdCompressor(level=level, dict_data=zstd.ZstdCompressionDict(raw)).compress(b)) + 4 for b in test)
        rows.append({"zstd_level": level, "dict_bytes": len(raw), "plain_test_bytes": plain, "precomputed_test_bytes": a, "loaded_per_block_test_bytes": b_,
                     "net_precomputed": (plain - a - len(raw)) / plain, "net_loaded_per_block": (plain - b_ - len(raw)) / plain})
        print(json.dumps(rows[-1]), flush=True)
json.dump({"what": "F73: the same test blocks packed with a precomputed dictionary and with the raw dictionary given per block (results/dict-levels/load_probe.py). Bytes only.", "test_blocks": len(test), "rows": rows}, open(out_path, "w"), indent=1)
open(out_path, "a").write("\n")
