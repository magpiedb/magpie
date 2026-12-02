"""F71 (ANU-72): the tables of results/disk-nonrepeat/ -> summary.json and TABLES.md. Bytes only; reads only the result
files of this folder and the old rival result files. Run: python3 results/disk-nonrepeat/table.py"""
import json
import os

HERE = os.path.dirname(os.path.abspath(__file__))
RES = os.path.dirname(HERE)
SETS = ["small", "real-wildchat"]
MODES = ["on", "off"]


def load(name):
    p = os.path.join(HERE, name)
    return json.load(open(p)) if os.path.exists(p) else None


def rival(name):
    return json.load(open(os.path.join(RES, name)))["disk_bytes"]


RIVALS = {"small": {"quickwit": rival("quickwit-default-small.json"), "openobserve": rival("openobserve-fts-small.json"), "clickhouse": rival("clickhouse-textindex-small.json")}}


def parts(tag, s, m):
    return load(f"parts-{tag}-{s}-{m}.json")


def kinds(p):
    """Disjoint parts of a store from disk::parts."""
    out = {}
    for ix in ("spans", "traces"):
        t = p["tantivy"][ix]
        out[f"{ix}.doc_store"] = sum(t["stored_docs"].values())
        for k in ("span_lists_total", "positions_total", "word_lists_total", "columns_total", "fieldnorms_total", "deletes"):
            out[f"{ix}.{k.replace('_total', '')}"] = t[k]
    out["other"] = p["disk_bytes"] - sum(out.values())
    return out


def pct(a, b):
    return f"{100 * a / b:.2f}%"


def mb(x):
    return f"{x / 1e6:,.3f}"


summary = {"sets": {}}
md = []

# 1. Baselines and the scratch control.
md.append("## Baselines (fresh loads, code 4171022's parent b22bf10 + disk tools; zstd9-b1048576)\n")
md.append("| set | pieces | store bytes | /raw | span doc store | traces index | segments (spans, traces) | scratch build, no switch |")
md.append("|---|---|---:|---:|---:|---:|---|---:|")
for s in SETS:
    summary["sets"][s] = {}
    for m in MODES:
        p = parts("base", s, m)
        sc = parts("scratch", s, m)
        k = kinds(p)
        row = {"disk_bytes": p["disk_bytes"], "raw_bytes": p["raw"]["file_bytes"], "parts": k, "segments": [p["tantivy"]["spans"]["segments"], p["tantivy"]["traces"]["segments"]], "scratch_disk_bytes": sc and sc["disk_bytes"]}
        summary["sets"][s][m] = row
        md.append(f"| {s} | {m} | {p['disk_bytes']:,} | {p['disk_bytes'] / row['raw_bytes']:.4f} | {k['spans.doc_store']:,} | {p['tantivy']['traces']['total']:,} | {row['segments']} | {f"{sc['disk_bytes']:,}" if sc else 'n/a'} |")

# 2. The level and block sweep.
md.append("\n## Experiment A: the doc store sweep (disk::recompress; the traces index stays zstd 3 / 16 KiB)\n")
md.append("Whole store = the store now + (the try's span doc store - the control try 9:1048576's). Saved: against the store now.\n")
md.append("| set | pieces | zstd | block | span doc store | whole store | saved | % of store |")
md.append("|---|---|---:|---:|---:|---:|---:|---:|")
for s in SETS:
    for m in MODES:
        tries = []
        for h in ("a", "b"):
            sw = load(f"sweep-{s}-{m}-{h}.json")
            if sw:
                tries += sw["tries"]
        if not tries:
            continue
        base = summary["sets"][s][m]["disk_bytes"]
        ctrl = next(t for t in tries if t["zstd_level"] == 9 and t["block_bytes"] == 1048576)
        actual = summary["sets"][s][m]["parts"]["spans.doc_store"]
        rows = []
        for t in sorted(tries, key=lambda t: (t["block_bytes"], t["zstd_level"])):
            whole = base + t["spans_store_bytes"] - ctrl["spans_store_bytes"]
            rows.append({**t, "whole_store": whole, "saved": base - whole})
            md.append(f"| {s} | {m} | {t['zstd_level']} | {t['block_bytes']:,} | {t['spans_store_bytes']:,} | {whole:,} | {base - whole:,} | {pct(base - whole, base)} |")
        tr = [{"zstd_level": t["zstd_level"], "block_bytes": t["block_bytes"], "traces_store_bytes": t["traces_store_bytes"]} for t in tries if t["block_bytes"] == 16384]
        summary["sets"][s][m]["sweep"] = {"control_try_spans_store": ctrl["spans_store_bytes"], "actual_spans_store": actual, "control_traces_store_3_16384": next((t["traces_store_bytes"] for t in tries if t["zstd_level"] == 3 and t["block_bytes"] == 16384), None), "rows": rows, "traces_16k": tr}

# 3. The dictionary arm.
md.append("\n## Experiment A: zstd with a trained dictionary (offline, disjoint trace-hours; python-zstandard)\n")
md.append("Net = plain - with the dictionary - the dictionary, on the TEST blocks. Store saving = (1 - with/plain) x the doc store of the store - the dictionary.\n")
md.append("| set | pieces | index | zstd | block | dict asked | dict bytes | plain (test) | with dict | net of plain | store saving | % of store |")
md.append("|---|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|")
for s in SETS:
    for m in MODES:
        d = load(f"dict-{s}-{m}.json")
        if not d:
            continue
        base = summary["sets"][s][m]["disk_bytes"]
        best = {}
        for ix in ("spans", "traces"):
            actual = summary["sets"][s][m]["parts"][f"{ix}.doc_store"]
            for a in d[ix]["arms"]:
                for x in a["dicts"]:
                    frac = 1 - x["with_dict_bytes"] / a["plain_bytes"]
                    saving = frac * actual - x["dict_bytes"] if (ix == "traces" or a["block_bytes"] == 1048576) and (ix == "traces" or a["zstd_level"] == 9) else None
                    x["store_saving_bytes"] = saving
                    if saving is not None and saving > best.get(ix, {"store_saving_bytes": -1e18})["store_saving_bytes"]:
                        best[ix] = {**x, "block_bytes": a["block_bytes"], "zstd_level": a["zstd_level"]}
                    md.append(f"| {s} | {m} | {ix} | {a['zstd_level']} | {a['block_bytes']:,} | {x['dict_size_asked']:,} | {x['dict_bytes']:,} | {a['plain_bytes']:,} | {x['with_dict_bytes']:,} | {pct(x['net_saving_bytes'], a['plain_bytes'])} | {'' if saving is None else f'{saving:,.0f}'} | {'' if saving is None else pct(saving, base)} |")
        summary["sets"][s][m]["dict_best"] = best

# 4. The marginal cost loads.
md.append("\n## Part 3: marginal cost loads (scratch build of experiment.patch)\n")
md.append("| set | pieces | switch | store bytes | saved against the scratch control | % of store | parts that moved (bytes) |")
md.append("|---|---|---|---:|---:|---:|---|")
for s in SETS:
    for m in MODES:
        ctrl = parts("scratch", s, m)
        if not ctrl:
            continue
        kc = kinds(ctrl)
        for tag, what in (("nonorms", "MAGPIE_EXP_NO_NORMS=1"), ("noprev", "MAGPIE_EXP_NO_PREVIEWS=1")):
            p = parts(tag, s, m)
            if not p:
                continue
            k = kinds(p)
            moved = {x: kc[x] - k[x] for x in kc if abs(kc[x] - k[x]) > 1000}
            saved = ctrl["disk_bytes"] - p["disk_bytes"]
            summary["sets"][s][m][tag] = {"disk_bytes": p["disk_bytes"], "control_disk_bytes": ctrl["disk_bytes"], "saved": saved, "moved": moved}
            md.append(f"| {s} | {m} | {what} | {p['disk_bytes']:,} | {saved:,} | {pct(saved, ctrl['disk_bytes'])} | {', '.join(f'{x} {v:,}' for x, v in moved.items())} |")

# 5. One segment per index.
md.append("\n## One segment per index (disk::merge_one on a copy; Quickwit's run on small had one split)\n")
md.append("| set | pieces | segments before | store bytes after | saved | % of store | parts that moved (bytes) |")
md.append("|---|---|---|---:|---:|---:|---|")
for s in SETS:
    for m in MODES:
        p = parts("one-segment", s, m) if os.path.exists(os.path.join(HERE, f"parts-one-segment-{s}-{m}.json")) else None
        if not p:
            continue
        base = summary["sets"][s][m]
        k, kb = kinds(p), base["parts"]
        moved = {x: kb[x] - k[x] for x in kb if abs(kb[x] - k[x]) > 100000}
        saved = base["disk_bytes"] - p["disk_bytes"]
        base["one_segment"] = {"disk_bytes": p["disk_bytes"], "saved": saved, "moved": moved}
        md.append(f"| {s} | {m} | {base['segments']} | {p['disk_bytes']:,} | {saved:,} | {pct(saved, base['disk_bytes'])} | {', '.join(f'{x} {v:,}' for x, v in moved.items())} |")

# 6. The Quickwit mapping in Tantivy 0.27 against Magpie, by part.
md.append("\n## Part 2: Quickwit's mapping built in Tantivy 0.27 (disk::rival) against Magpie, by part (MB)\n")
for s in SETS:
    r = load(f"rival-quickwit-mapping-{s}.json")
    if not r:
        continue
    t = r["tantivy"]
    rq = {"doc_store": sum(t["stored_docs"].values()), "span_lists": t["span_lists_total"], "positions": t["positions_total"], "word_lists": t["word_lists_total"], "columns": t["columns_total"], "fieldnorms": t["fieldnorms_total"]}
    rq["other"] = r["disk_bytes"] - sum(rq.values())
    summary["sets"][s]["rival_quickwit_mapping"] = {"disk_bytes": r["disk_bytes"], "parts": rq, "by_field": {k: t[k] for k in ("word_lists", "span_lists", "positions", "columns", "fieldnorms")}}
    md.append(f"\n{s}: Quickwit mapping in Tantivy 0.27, one segment: {r['disk_bytes']:,} bytes ({r['disk_bytes'] / summary['sets'][s]['on']['raw_bytes']:.4f} of raw)" + (f"; Quickwit 0.9.3 measured (old run): {RIVALS[s]['quickwit']:,}" if s in RIVALS else "") + "\n")
    md.append("| part | Quickwit mapping | Magpie off: spans | Magpie off: traces | Magpie on: spans | Magpie on: traces |")
    md.append("|---|---:|---:|---:|---:|---:|")
    for part in ("doc_store", "span_lists", "positions", "word_lists", "columns", "fieldnorms", "other"):
        cells = []
        for m in ("off", "on"):
            k = summary["sets"][s][m]["parts"]
            if part == "other":
                cells += [mb(k["other"] + k["spans.deletes"]), mb(k["traces.deletes"])]
            else:
                cells += [mb(k[f"spans.{part}"]), mb(k[f"traces.{part}"])]
        md.append(f"| {part} | {mb(rq[part])} | " + " | ".join(cells) + " |")

summary["rivals_small"] = RIVALS["small"]
json.dump(summary, open(os.path.join(HERE, "summary.json"), "w"), indent=1)
open(os.path.join(HERE, "TABLES.md"), "w").write("\n".join(md) + "\n")
print("\n".join(md))

# 7. The main table of F71: each idea alone against the store with pieces on (the store compared with the rivals).
def sweep_saved(s, level, block):
    sw = summary["sets"][s]["on"].get("sweep")
    r = sw and next((r for r in sw["rows"] if r["zstd_level"] == level and r["block_bytes"] == block), None)
    return r and r["saved"]


def traces_level_saved(s, level):
    sw = summary["sets"][s]["on"].get("sweep")
    if not sw:
        return None
    by = {t["zstd_level"]: t["traces_store_bytes"] for t in sw["traces_16k"]}
    return level in by and 3 in by and by[3] - by[level]


def dict_saved(s, ix):
    b = summary["sets"][s]["on"].get("dict_best", {}).get(ix)
    return b and round(b["store_saving_bytes"])


def load_saved(s, tag, ctrl="scratch"):
    p, c = parts(tag, s, "on"), parts(ctrl, s, "on")
    return p and c and c["disk_bytes"] - p["disk_bytes"]


def combo_saved(s):
    p = parts("combo-one-segment", s, "on")
    return p and summary["sets"][s]["on"]["disk_bytes"] - p["disk_bytes"]


def w_bytes(s):
    t = summary["sets"][s]["on"]
    p = parts("base", s, "on")["tantivy"]["spans"]
    return sum(p[k].get(f, 0) for k in ("word_lists", "span_lists", "positions") for f in ("w_in", "w_out"))


IDEAS = [
    ("zstd 19, span blocks 1 MiB (as today)", lambda s: sweep_saved(s, 19, 1048576), "sweep"),
    ("zstd 22, span blocks 1 MiB", lambda s: sweep_saved(s, 22, 1048576), "sweep"),
    ("zstd 19, span blocks 4 MiB", lambda s: sweep_saved(s, 19, 4194304), "sweep"),
    ("ESTIMATE: zstd dictionary on span blocks (level 9, 1 MiB; best size; offline ratio x the real doc store, net of the dictionary)", lambda s: dict_saved(s, "spans"), "dict, estimate"),
    ("summary blocks zstd 19 (16 KiB as today)", lambda s: traces_level_saved(s, 19), "sweep"),
    ("ESTIMATE: zstd dictionary on summary blocks (level 3, 16 KiB; best size; offline ratio x the real doc store, net)", lambda s: dict_saved(s, "traces"), "dict, estimate"),
    ("no fieldnorms on the 9 number fields", lambda s: load_saved(s, "nonorms"), "load"),
    ("range-only fields as columns, not indexed (5 fields)", lambda s: load_saved(s, "rangecol"), "load"),
    ("the two above together", lambda s: load_saved(s, "lossless"), "load"),
    ("one segment per index", lambda s: summary["sets"][s]["on"].get("one_segment", {}).get("saved"), "merge"),
    ("word lists as sstable (Tantivy feature `quickwit`)", lambda s: load_saved(s, "sstable", "base"), "load"),
    ("COMBINED, one real run: no norms + range columns + zstd 19 / 1 MiB + one segment", combo_saved, "load+merge"),
    ("(a cost, not an option) no previews: tr_input/tr_output + pv_in/pv_out", lambda s: load_saved(s, "noprev"), "load"),
    ("(a ceiling, not an option) W: all its bytes (F68)", w_bytes, "parts"),
]
qw_emul = {s: (load(f"rival-quickwit-mapping-sstable-{s}.json") or {}).get("disk_bytes") for s in SETS}
summary["ideas"] = []
md.append("\n## F71: each idea alone, against the store with pieces on\n")
md.append(f"Store with pieces on: small {summary['sets']['small']['on']['disk_bytes']:,}, real-wildchat {summary['sets']['real-wildchat']['on']['disk_bytes']:,}. Rivals on small (old runs): Quickwit {RIVALS['small']['quickwit']:,}, OpenObserve {RIVALS['small']['openobserve']:,}. On real-wildchat no rival was run: the Quickwit mapping in Tantivy 0.27 with sstable word lists (disk::rival, sstable-rival) is {qw_emul['real-wildchat']:,} (EMULATED, not Quickwit; on small the same emulation gives {qw_emul['small']:,} against Quickwit's measured {RIVALS['small']['quickwit']:,}).\n")
md.append("| idea | small saved | % | real-wildchat saved | % | small: gap to Quickwit after | small: gap to OpenObserve after | wildchat: gap to the emulated Quickwit after | source |")
md.append("|---|---:|---:|---:|---:|---:|---:|---:|---|")
for name, f, src in IDEAS:
    row = {"idea": name, "source": src}
    cells = []
    for s in SETS:
        v = f(s)
        row[s] = v
        base = summary["sets"][s]["on"]["disk_bytes"]
        cells += [f"{v:,}" if v is not None else "n/a", pct(v, base) if v is not None else ""]
    sm, wc = row["small"], row["real-wildchat"]
    bs, bw = summary["sets"]["small"]["on"]["disk_bytes"], summary["sets"]["real-wildchat"]["on"]["disk_bytes"]
    gq = sm is not None and bs - sm - RIVALS["small"]["quickwit"]
    go = sm is not None and bs - sm - RIVALS["small"]["openobserve"]
    gw = wc is not None and qw_emul["real-wildchat"] and bw - wc - qw_emul["real-wildchat"]
    row.update({"gap_quickwit_small": gq, "gap_openobserve_small": go, "gap_emulated_quickwit_wildchat": gw})
    summary["ideas"].append(row)
    f_ = lambda g: "n/a" if g is None or g is False else f"{g:,}"
    md.append(f"| {name} | {cells[0]} | {cells[1]} | {cells[2]} | {cells[3]} | {f_(gq)} | {f_(go)} | {f_(gw)} | {src} |")

json.dump(summary, open(os.path.join(HERE, "summary.json"), "w"), indent=1)
open(os.path.join(HERE, "TABLES.md"), "w").write("\n".join(md) + "\n")
print("\n".join(md[-(len(IDEAS) + 4):]))

# 8. The condensed tables of docs/FINDINGS.md F71 -> F71-tables.md.
f71 = []
f71.append("SWEEP\n\n| zstd | block | `small`: span doc store | whole store | saved | % | `real-wildchat`: span doc store | whole store | saved | % |")
f71.append("|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|")
keys = sorted({(r["zstd_level"], r["block_bytes"]) for s in SETS for r in summary["sets"][s]["on"].get("sweep", {}).get("rows", []) if r["block_bytes"] >= 1000000}, key=lambda k: (k[1], k[0]))
for lvl, blk in keys:
    cells = []
    for s in SETS:
        r = next((r for r in summary["sets"][s]["on"].get("sweep", {}).get("rows", []) if (r["zstd_level"], r["block_bytes"]) == (lvl, blk)), None)
        base = summary["sets"][s]["on"]["disk_bytes"]
        cells += [f"{r['spans_store_bytes']:,}", f"{r['whole_store']:,}", f"{r['saved']:,}", pct(r["saved"], base)] if r else ["n/a"] * 4
    f71.append(f"| {lvl} | {blk:,} | " + " | ".join(cells) + " |")
f71.append("\nSUMMARY BLOCKS (16 KiB)\n\n| zstd | `small` traces doc store | `real-wildchat` traces doc store |\n|---:|---:|---:|")
for lvl in (3, 9, 19):
    cells = [next((f"{t['traces_store_bytes']:,}" for t in summary["sets"][s]["on"].get("sweep", {}).get("traces_16k", []) if t["zstd_level"] == lvl), "n/a") for s in SETS]
    f71.append(f"| {lvl} | " + " | ".join(cells) + " |")
f71.append("\nDICT\n\n| index | zstd | block | dictionary | `small`: plain (test) | with | net % of plain | store saving | `real-wildchat`: plain (test) | with | net % of plain | store saving |")
f71.append("|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|")
ds = {s: load(f"dict-{s}-on.json") for s in SETS}
if all(ds.values()):
    for ix in ("spans", "traces"):
        for ai, a in enumerate(ds["small"][ix]["arms"]):
            for xi, x in enumerate(a["dicts"]):
                cells = []
                for s in SETS:
                    aa = ds[s][ix]["arms"][ai]
                    xx = aa["dicts"][xi]
                    actual = summary["sets"][s]["on"]["parts"][f"{ix}.doc_store"]
                    whole = ix == "traces" or (aa["block_bytes"] == 1048576 and aa["zstd_level"] == 9)
                    sv = (1 - xx["with_dict_bytes"] / aa["plain_bytes"]) * actual - xx["dict_bytes"] if whole else None
                    cells += [f"{aa['plain_bytes']:,}", f"{xx['with_dict_bytes']:,}", pct(xx["net_saving_bytes"], aa["plain_bytes"]), "" if sv is None else f"{sv:,.0f}"]
                f71.append(f"| {ix} | {a['zstd_level']} | {a['block_bytes']:,} | {x['dict_bytes']:,} | " + " | ".join(cells) + " |")
for s in SETS:
    d19 = load(f"dict-level19-{s}-on.json")
    if d19:
        for a in d19["spans"]["arms"]:
            for x in a["dicts"]:
                f71.append(f"\nlevel {a['zstd_level']}, {s}: plain {a['plain_bytes']:,}, with a dictionary of {x['dict_bytes']:,}: {x['with_dict_bytes']:,}, gross {pct(a['plain_bytes'] - x['with_dict_bytes'], a['plain_bytes'])}, net of the dictionary {pct(x['net_saving_bytes'], a['plain_bytes'])}")
f71.append("\nMARGINAL\n")
for tag, what, ctrl in (("nonorms", "`MAGPIE_EXP_NO_NORMS=1`", "scratch"), ("rangecol", "`MAGPIE_EXP_RANGE_COLUMNS=1`", "scratch"), ("lossless", "both", "scratch"), ("sstable", "sstable word lists", "base"), ("noprev", "`MAGPIE_EXP_NO_PREVIEWS=1`", "scratch")):
    for m in MODES:
        cells, moved = [], set()
        for s in SETS:
            p, c = parts(tag, s, m), parts(ctrl, s, m)
            if not (p and c):
                cells += ["n/a", ""]
                continue
            v = c["disk_bytes"] - p["disk_bytes"]
            cells += [f"{v:,}", pct(v, c["disk_bytes"])]
            kc, k = kinds(c), kinds(p)
            moved |= {x for x in kc if kc[x] - k[x] > 100000}
        f71.append(f"| {what} | {m} | " + " | ".join(cells) + f" | {', '.join(sorted(moved))} |")
f71.append("\nCOMBO\n")
for s in SETS:
    for m in MODES:
        p = parts("combo-one-segment", s, m)
        if p:
            base = summary["sets"][s][m]["disk_bytes"]
            ing = load(f"combo-ingest-{s}-{m}.json")
            f71.append(f"{s} {m}: {p['disk_bytes']:,} (saved {base - p['disk_bytes']:,}, {pct(base - p['disk_bytes'], base)}; /raw {p['disk_bytes'] / summary['sets'][s][m]['raw_bytes']:.4f})")
open(os.path.join(HERE, "F71-tables.md"), "w").write("\n".join(f71) + "\n")
