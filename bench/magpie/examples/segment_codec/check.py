"""Check the before/after aggregates in a result directory."""

import json
import pathlib
import sys

if not __debug__:
    raise RuntimeError("checks must be enabled")
root = pathlib.Path(sys.argv[1])
files = [
    "real-swe-smith-full-history",
    "real-lmcache",
    "real-swe-smith",
    "real-lmcache-new",
    "real-wildchat",
    "heavy",
    "small",
]
out = []
for name in files:

    def read(s, name=name):
        return json.loads((root / (name + "-" + s + ".json")).read_bytes())

    off, on = read("off"), read("on")
    q = read("on-with-truth") if name == files[0] else on
    r = read("final")
    assert on["published"] == r["base"]
    assert on["dataset"] == off["dataset"] == q["dataset"] == r["dataset"] == name
    assert all(a["sha256"] == on["sha256"] for a in (q, off))
    assert len(r["segments"]) == on["indexes"]["spans"]["segments"]
    wanted = {f"Q{i}" for i in range(1, 9)}
    if not name.startswith("real"):
        wanted.update(f"Q{i}" for i in range(12, 24) if i not in (16, 21))
        wanted.update(["Q16a", "Q16b", "Q21a", "Q21b"])
    assert set(q["checks"]) == wanted
    for side in (on, off, q):
        assert side["published"] == sum(
            sum(t["parts"].values()) for t in side["indexes"].values()
        )
    for part, key in [("input", "index"), ("output", "index"), ("pool", "pool")]:
        for seg in r["segments"]:
            assert seg["proposed"][part] == (
                seg[part]["word_bytes"] + seg[part]["use_bytes"]
                if key == "index"
                else seg[part]["bytes"]
            )
    assert r["index_baseline"] == sum(
        seg["original"][k] for seg in r["segments"] for k in ["input", "output"]
    )
    assert r["index_saved"] == r["index_baseline"] - sum(
        seg["proposed"][k] for seg in r["segments"] for k in ["input", "output"]
    )
    assert (
        r["pool_baseline"]
        == sum(seg["original"]["pool"] for seg in r["segments"])
        == on["indexes"]["spans"]["parts"]["store"]
    )
    assert r["pool_saved"] == r["pool_baseline"] - sum(
        seg["proposed"]["pool"] for seg in r["segments"]
    )
    assert (
        q["export"] == on["export"] == off["export"]
        and on["raw"] == off["raw"] == q["raw"] == r["raw"]
    )
    assert q["checks"] == off["checks"] and len(q["checks"]) == (
        8 if name.startswith("real") else 22
    )
    assert on["pieces"] and q["pieces"] and not off["pieces"]
    assert on["folder"] < off["folder"] and on["published"] < off["published"]
    z = [s[k] for s in r["segments"] for k in ["input", "output"]]
    p = [s["pool"] for s in r["segments"]]
    assert sum(a["docs"] for a in p) == on["spans"] == off["spans"]
    hybrid = sum(a["hybrid_word_bytes"] + a["use_bytes"] for a in z)
    cap = max(a["hybrid_max_pages"] for a in z)
    assert cap <= 8
    select = sum(a["choose_per_group"] for a in p)
    repack = sum(a["repacked"] for a in p)
    assert select <= repack
    b = r["base"]
    result = {
        "name": name,
        "spans": on["spans"],
        "queries": len(q["checks"]),
        "raw": r["raw"],
        "off": off["published"],
        "on": b,
        "folder_off": off["folder"],
        "folder_on": on["folder"],
        "positions": sum(a["positions"] for a in z),
        "seams": sum(a["seams"] for a in z),
        "distinct": sum(a["distinct"] for a in z),
        "index_before": r["index_baseline"],
        "index_gain": r["index_saved"],
        "hybrid_gain": r["index_baseline"] - hybrid,
        "store_before": r["pool_baseline"],
        "pool_gain": r["pool_saved"],
        "repack_gain": r["pool_baseline"] - repack,
        "selected_pool_gain": r["pool_baseline"] - select,
        "max_pages": max(a["cold_pages_max"] for a in z),
        "hybrid_max_pages": cap,
        "hybrid_max_word_bytes": max(a["hybrid_max_word_page_bytes"] for a in z),
        "pool_max_pages": max(a["pages_max"] for a in p),
        "raw_reused": sum(a["raw_reused"] for a in p),
    }
    out.append(result)
    print(
        name,
        result["spans"],
        result["queries"],
        b,
        off["published"],
        "%.2f%%" % (100 * (1 - b / off["published"])),
        "%.2fx" % (r["raw"] / b),
        "%.2f%%" % (100 * (r["index_saved"] + r["pool_saved"]) / b),
        "%.2f%%" % (100 * (result["hybrid_gain"] + result["selected_pool_gain"]) / b),
        cap,
        result["raw_reused"],
    )
print(
    "sum", *[sum(r[k] for r in out) for k in ["spans", "positions", "queries", "seams"]]
)
if out != json.loads((root / "summary.json").read_text()):
    raise ValueError("summary differs")
