"""Step 0 of docs/DESIGN-TEXTSTORE.md (revision 2): ONE complete layout of the text store per data set, offline, bytes only.

Inputs (made by step0.sh): the store (its span `.store` files, for Tantivy's file footer), `<work>/spans.texts` and
`split.json` from `disk::split` (crates/core/src/disk.rs: the moved values of each document, and the span doc store
stored again whole and without the texts, per segment, by Tantivy's own StoreWriter), `parts.json` (`disk::parts`),
`boundaries.json` (the store's bytes at three boundaries) and the data file (for the commits of the load).

The layout (design section 2.2): one text file per segment = header (16 bytes) + the dictionary when the segment has
one + blocks + an index of blocks (12 bytes per block) + a footer (16 bytes) + Tantivy's file footer (as long as the
segment's real `.store` footer). A document's record: for the input, then the output: VInt count of values, for each
value VInt length + bytes, VInt length of the end bytes + bytes. A block: the records of consecutive documents, a u32
offset per document and a u32 count; it closes as Tantivy's does (bytes + 8 per document over 1 MiB); packed as a u32
length + one zstd frame at level 9.

Which segments get a dictionary (D221): a segment that a MERGE wrote, with at least 64 MiB of text. Which final
segments are merge outputs: the load's commits are made again from the data file with the bench's rule (a batch of 1000
lines; a commit when the batch makes the uncommitted bytes 64 MiB or more; one at the end); a segment whose document
count is one commit's count is a commit's own segment (fresh), any other count is a merge of several (checked: the
counts add up to the spans). Its dictionary: trained on that segment's own live records (seeded shuffle, at most 100
times the dictionary and 64 MB), 1 MiB when the segment holds 256 MiB of text or more, else 256 KiB; kept only when
the blocks with it plus the dictionary are smaller than without (D221's fallback).

Arms: B = the split, no dictionary; C = dictionaries on the merge outputs of >= 64 MiB (the policy); D = dictionaries
on every final segment of >= 64 MiB (optimistic: as if every one were rewritten); E = on every final segment.
Every block is unpacked again and every record compared with its values (a FAIL stops the run).

The change of an arm against the store = (doc store without texts + text files) - (whole documents stored again): both
sides stored again the same way, so the stacked short blocks of today's store cancel. Totals = the measured store +
that change. Output: bytes and counts, never a text or a dictionary.
Usage: /tmp/magpie-dict-venv/bin/python -I step0.py <store> <work> <split.json> <parts.json> <boundaries.json> <spans.ndjson> <out.json> <label>
"""
import hashlib
import json
import os
import random
import struct
import sys

import zstandard as zstd

BLOCK = 1 << 20
LEVEL = 9
T = 64 << 20  # D221: the text of a merge output that gets a dictionary
HEADER, FOOTER, PER_BLOCK = 16, 16, 12
COMMIT_EVERY = 64 << 20  # bench/magpie/src/main.rs COMMIT_EVERY_BYTES
BATCH = 1000


def vint(n):
    out = bytearray()
    while True:
        b = n & 0x7F
        n >>= 7
        if n:
            out.append(b | 0x80)
        else:
            out.append(b)
            return bytes(out)


def read_vint(b, i):
    n = shift = 0
    while True:
        x = b[i]
        i += 1
        n |= (x & 0x7F) << shift
        if x < 0x80:
            return n, i
        shift += 7


def encode(rec):
    out = bytearray()
    for vals, end in rec:
        out += vint(len(vals))
        for v in vals:
            out += vint(len(v)) + v
        out += vint(len(end)) + end
    return bytes(out)


def decode(b):
    i, rec = 0, []
    for _ in range(2):
        n, i = read_vint(b, i)
        vals = []
        for _ in range(n):
            ln, i = read_vint(b, i)
            vals.append(b[i : i + ln])
            i += ln
        ln, i = read_vint(b, i)
        rec.append((vals, b[i : i + ln]))
        i += ln
    assert i == len(b)
    return rec


def texts(path):
    """[(segment id, [record or None for a deleted document])]"""
    data = open(path, "rb").read()
    segs, i = [], 0
    while i < len(data):
        n = data[i]
        seg = data[i + 1 : i + 1 + n].decode()
        (max_doc,) = struct.unpack_from("<I", data, i + 1 + n)
        i += 1 + n + 4
        docs = []
        for _ in range(max_doc):
            deleted = data[i]
            i += 1
            rec = []
            for _ in range(2):
                (cnt,) = struct.unpack_from("<I", data, i)
                i += 4
                vals = []
                for _ in range(cnt):
                    (ln,) = struct.unpack_from("<I", data, i)
                    vals.append(data[i + 4 : i + 4 + ln])
                    i += 4 + ln
                (ln,) = struct.unpack_from("<I", data, i)
                end = data[i + 4 : i + 4 + ln]
                i += 4 + ln
                rec.append((vals, end))
            docs.append(None if deleted else rec)
        segs.append((seg, docs))
    return segs


def blocks_of(encoded):
    """Tantivy's block rule over the records of the live documents, in order."""
    out, cur, size = [], [], 0
    for r in encoded:
        cur.append(r)
        size += len(r)
        if size + 8 * len(cur) > BLOCK:
            out.append(cur)
            cur, size = [], 0
    if cur:
        out.append(cur)
    return out


def payload(recs):
    offs, pos = [], 0
    for r in recs:
        offs.append(pos)
        pos += len(r)
    return b"".join(recs) + struct.pack(f"<{len(offs)}I", *offs) + struct.pack("<I", len(recs))


def pack(blocks, cd=None):
    c = zstd.ZstdCompressor(level=LEVEL, dict_data=cd) if cd else zstd.ZstdCompressor(level=LEVEL)
    d = zstd.ZstdDecompressor(dict_data=cd) if cd else zstd.ZstdDecompressor()
    total = 0
    for recs in blocks:
        p = payload(recs)
        frame = c.compress(p)
        back = d.decompress(frame, max_output_size=len(p))
        (count,) = struct.unpack_from("<I", back, len(back) - 4)
        offs = list(struct.unpack_from(f"<{count}I", back, len(back) - 4 - 4 * count)) + [len(back) - 4 - 4 * count]
        if count != len(recs) or any(back[offs[k] : offs[k + 1]] != recs[k] for k in range(count)):
            raise SystemExit("FAIL: a block did not come back the same")
        total += 4 + len(frame)
    return total


def commits(data_file):
    sizes, uncommitted, batch, pending = [], 0, 0, 0
    with open(data_file, "rb") as f:
        for line in f:
            uncommitted += len(line)
            batch += 1
            if batch == BATCH:
                pending += batch
                batch = 0
                if uncommitted >= COMMIT_EVERY:
                    sizes.append(pending)
                    pending, uncommitted = 0, 0
    pending += batch
    sizes.append(pending)
    return [s for s in sizes if s]


def tantivy_footer(store_file):
    buf = open(store_file, "rb").read()
    footer_len, magic = struct.unpack_from("<II", buf, len(buf) - 8)
    assert magic == 1337
    return footer_len + 8


def main():
    store, work, split_path, parts_path, bounds_path, data_file, out_path, label = sys.argv[1:9]
    split = {s["segment"]: s for s in json.load(open(split_path))["segments"]}
    parts = json.load(open(parts_path))
    bounds = json.load(open(bounds_path))
    cs = commits(data_file)
    one = set(cs)
    rows = []
    for seg, docs in texts(os.path.join(work, "spans.texts")):
        s = split[seg]
        live = [r for r in docs if r is not None]
        enc = [encode(r) for r in live]
        for r, e in zip(live, enc):  # the encoding itself
            if decode(e) != r:
                raise SystemExit("FAIL: a record does not decode to its values")
        blocks = blocks_of(enc)
        plain = pack(blocks)
        text_bytes = sum(len(v) for r in live for vals, end in r for v in vals + [end])
        assert text_bytes == s["text_bytes"], (seg, text_bytes, s["text_bytes"])
        merged = s["max_doc"] not in one
        row = {
            "segment_sha256": hashlib.sha256(seg.encode()).hexdigest()[:16], "max_doc": s["max_doc"], "live_docs": len(live),
            "merge_output": merged, "text_bytes": text_bytes, "record_bytes": sum(map(len, enc)), "blocks": len(blocks),
            "largest_record_bytes": max(map(len, enc), default=0), "records_over_one_block": sum(len(e) > BLOCK for e in enc),
            "blocks_plain_bytes": plain, "index_bytes": PER_BLOCK * len(blocks), "header_footer_bytes": HEADER + FOOTER + tantivy_footer(os.path.join(store, f"{seg}.store")),
            "whole_docs_stored_again": s["whole_docs_stored_again"], "docs_without_texts_stored_again": s["docs_without_texts_stored_again"],
        }
        # Every segment gets the dictionary measured; the arms below choose which segments use it.
        size = (1 << 20) if text_bytes >= (256 << 20) else (256 << 10)
        pool = enc[:]
        random.Random(220 + len(enc)).shuffle(pool)
        pick, total = [], 0
        for e in pool:
            if total >= min(64 << 20, 100 * size):
                break
            pick.append(e)
            total += len(e)
        try:
            raw = zstd.train_dictionary(size, pick, level=LEVEL, threads=4).as_bytes()
            cd = zstd.ZstdCompressionDict(raw)
            cd.precompute_compress(level=LEVEL)
            with_dict = pack(blocks, cd)
            row.update({"dict_size_asked": size, "dict_bytes": len(raw), "train_samples": len(pick), "train_sample_bytes": total, "blocks_with_dict_bytes": with_dict})
        except zstd.ZstdError as e:  # too few samples in a small segment: no dictionary
            row.update({"dict_size_asked": size, "dict_bytes": 0, "train_error": type(e).__name__, "blocks_with_dict_bytes": None})
        rows.append(row)
        print(json.dumps({k: row[k] for k in ("max_doc", "merge_output", "text_bytes", "blocks_plain_bytes", "dict_bytes", "blocks_with_dict_bytes")}), flush=True)
    assert sum(r["max_doc"] for r in rows) == sum(cs), ("the commits do not add up to the segments", sum(cs))

    def text_file(r, use_dict):
        if use_dict and r.get("blocks_with_dict_bytes") is not None and r["blocks_with_dict_bytes"] + r["dict_bytes"] < r["blocks_plain_bytes"]:
            return r["blocks_with_dict_bytes"] + r["dict_bytes"] + r["index_bytes"] + r["header_footer_bytes"], True
        return r["blocks_plain_bytes"] + r["index_bytes"] + r["header_footer_bytes"], False

    rules = {
        "B_split_no_dictionary": lambda r: False,
        "C_dictionaries_on_merge_outputs_of_64MiB": lambda r: r["merge_output"] and r["text_bytes"] >= T,
        "D_dictionaries_on_every_segment_of_64MiB": lambda r: r["text_bytes"] >= T,
        "E_dictionaries_on_every_segment": lambda r: True,
    }
    whole = sum(r["whole_docs_stored_again"] for r in rows)
    rest = sum(r["docs_without_texts_stored_again"] for r in rows)
    arms = {}
    for name, rule in rules.items():
        files = [text_file(r, rule(r)) for r in rows]
        tf = sum(f[0] for f in files)
        change = rest + tf - whole
        arms[name] = {
            "segments_with_a_dictionary": sum(f[1] for f in files), "dictionary_bytes": sum(r["dict_bytes"] for r, f in zip(rows, files) if f[1]),
            "text_files_bytes": tf, "doc_store_without_texts": rest, "change_against_the_store": change,
            "live_files_bytes": bounds["live_files_bytes"] + change, "store_files_bytes": bounds["store_files_bytes"] + change,
            "allocated_bytes_estimate": bounds["allocated_bytes"] + change, "disk_bytes": parts["disk_bytes"] + change,
        }
    out = {
        "what": "Step 0 of docs/DESIGN-TEXTSTORE.md revision 2 (results/textstore/step0.py): one complete layout of the text store per data set, offline. Bytes and counts; no text, no dictionary. change = (doc store without texts + text files) - (whole documents stored again), both stored again by Tantivy's StoreWriter with the store's settings. live/store/allocated = the store's measured boundary + change (allocated: an estimate, each new file rounds up to its own 4 KiB).",
        "label": label, "zstandard": zstd.__version__, "zstd_lib": ".".join(map(str, zstd.ZSTD_VERSION)),
        "data_sha256": bounds.get("data_sha256"), "commits": len(cs), "commit_spans": cs,
        "store_disk_bytes": parts["disk_bytes"], "span_doc_store_files": sum(parts["tantivy"]["spans"]["stored_docs"].values()),
        "whole_docs_stored_again": whole, "boundaries": bounds, "segments": rows, "arms": arms,
    }
    json.dump(out, open(out_path, "w"), indent=1)
    open(out_path, "a").write("\n")


if __name__ == "__main__":
    main()
