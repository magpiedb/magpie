"""F74: the table of results/f74 -> TABLES.md and summary.json. Bytes only. Run: python3 results/f74/table.py"""
import json
import os

HERE = os.path.dirname(os.path.abspath(__file__))
SETS = ["small", "real-wildchat", "real-swe-smith"]
QUICKWIT_DU = 477_106_176  # results/quickwit-default-small.json: du of qwdata/indexes/spans (one split + metastore.json)
SMALL_DU = 544_305_152  # results/textstore/step0-boundaries-small-on.json: du of the same store (schema 12, pieces on)


def J(name):
    return json.load(open(os.path.join(HERE, name)))


def lists(u, field):
    return u[field]["word_lists"] + u[field]["span_lists"]


rows = {}
for s in SETS:
    d = J(f"idlists-{s}-on.json")
    w = J(f"shared-w-{s}-on.json")
    sp, tr, fo = d["store_span_index"], d["store_traces_index"], d["forms"]
    form = lambda name: fo[f"{name}.word_lists"] + fo[f"{name}.span_lists"]
    rows[s] = {
        "store": J(f"parts-{s}-on.json")["disk_bytes"],
        "parent_span_id: drop its terms (kept stored)": lists(sp, "parent_span_id"),
        "tr_root_span_id: drop its terms (column kept)": lists(tr, "tr_root_span_id"),
        "tr_id: drop the duplicate (summaries found by trace_id and doc_type)": lists(tr, "tr_id"),
        "span_id: a term of a 64-bit hash of (trace id, span id) in place of its terms": form("span_term") - form("pair_hash"),
        "trace_id: a term of a 64-bit hash in place of its terms (span index)": form("trace_term") - form("trace_hash"),
        "span_id: no terms (the trace's term, then its span_id column)": form("span_term"),
        "Experiment B, H1: W shared per trace and hour, exact membership": w["today_w"]["bytes"] - w["h1_per_trace_hour"]["bytes"],
        "Experiment B, H2: W as the words of each pointed piece (membership by r_piece)": w["today_w"]["bytes"] - w["h2_per_pointed_piece"]["bytes"],
        "no W at all (found at query time from positions, o_in and r_piece)": w["today_w"]["bytes"],
        "_W today": w["today_w"]["bytes"],
        "_spans_per_trace": d["spans_per_trace"],
        "_check_span_term_equals_store": form("span_term") == lists(sp, "span_id"),
        "_check_trace_term_equals_store": form("trace_term") == lists(sp, "trace_id"),
        "_check_parent_term_equals_store": form("parent_term") == lists(sp, "parent_span_id"),
        "_samples": w["samples"],
    }

ideas = [k for k in rows["small"] if not k.startswith("_") and k != "store"]
md = ["| idea | small | % | real-wildchat | % | real-swe-smith | % | small: gap to Quickwit at file lengths | small: gap at du (estimate) |", "|---|---:|---:|---:|---:|---:|---:|---:|---:|"]
for k in ideas:
    cells = []
    for s in SETS:
        v = rows[s][k]
        cells += [f"{v:,}", f"{100 * v / rows[s]['store']:.2f}%"]
    gf = rows["small"]["store"] - rows["small"][k] - QUICKWIT_DU
    gd = SMALL_DU - rows["small"][k] - QUICKWIT_DU
    md.append(f"| {k} | " + " | ".join(cells) + f" | {gf:,} | {gd:,} |")
lossless = ["parent_span_id: drop its terms (kept stored)", "tr_root_span_id: drop its terms (column kept)", "tr_id: drop the duplicate (summaries found by trace_id and doc_type)"]
combos = {
    "the three lossless drops with no read change": lossless,
    "+ span_id pair hash": lossless + ["span_id: a term of a 64-bit hash of (trace id, span id) in place of its terms"],
    "+ span_id no terms": lossless + ["span_id: no terms (the trace's term, then its span_id column)"],
    "+ span_id no terms + no W": lossless + ["span_id: no terms (the trace's term, then its span_id column)", "no W at all (found at query time from positions, o_in and r_piece)"],
}
md.append("")
md.append("| sum of disjoint fields (arithmetic, not one measured store) | small | real-wildchat | real-swe-smith | small: gap at file lengths | small: gap at du (estimate) |")
md.append("|---|---:|---:|---:|---:|---:|")
for name, keys in combos.items():
    vals = [sum(rows[s][k] for k in keys) for s in SETS]
    md.append(f"| {name} | " + " | ".join(f"{v:,} ({100 * v / rows[s]['store']:.2f}%)" for v, s in zip(vals, SETS)) + f" | {rows['small']['store'] - vals[0] - QUICKWIT_DU:,} | {SMALL_DU - vals[0] - QUICKWIT_DU:,} |")
md.append("")
md.append("| read counts, sums over 10 sample words of W (hashes in shared-w-*.json) | class | today: W entries | H1: groups; members decoded | H2: piece documents; r_piece entries | no W: owner documents to read positions |")
md.append("|---|---|---:|---:|---:|---:|")
for s in SETS:
    for c, v in rows[s]["_samples"].items():
        md.append(f"| {s} | {c} | {v['today_w_entries']:,} | {v['h1_groups']:,}; {v['h1_members_decoded']:,} | {v['h2_piece_documents']:,}; {v['h2_r_piece_entries']:,} | {v['no_w_owner_documents_to_read_positions']:,} |")
open(os.path.join(HERE, "TABLES.md"), "w").write("\n".join(md) + "\n")
json.dump(rows, open(os.path.join(HERE, "summary.json"), "w"), indent=1)
print("\n".join(md))
for s in SETS:
    print(s, {k: rows[s][k] for k in rows[s] if k.startswith("_check")}, rows[s]["_spans_per_trace"])
