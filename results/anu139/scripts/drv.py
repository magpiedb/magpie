"""<python with magpiedb> drv.py <store> <options JSON> <in.jsonl> <out.jsonl>: one call per line in, one answer per line out."""
import json, re, sys
import magpiedb
d, opts, inp, outp = sys.argv[1:5]
opts = {re.sub("[A-Z]", lambda m: "_" + m[0].lower(), k): v for k, v in json.loads(opts).items()}
with magpiedb.Store.open(d, **opts) as st, open(outp, "w", encoding="utf-8") as out:
    for line in open(inp, encoding="utf-8"):
        c = json.loads(line); call, arg = c["call"], c.get("arg")
        f = getattr(st, re.sub("[A-Z]", lambda m: "_" + m[0].lower(), call))
        try:
            if call in ("export", "exportScores"):
                l = [x for chunk in f(arg) for x in chunk.split("\n") if x]
                r = {"ok": l if call == "export" else sorted(l)}
            elif c.get("walk"):
                pages, cur = [], None
                for _ in range(200):
                    pages.append(f({**arg, "cursor": cur})); cur = pages[-1]["nextCursor"]
                    if not cur: break
                r = {"ok": pages}
            else: r = {"ok": f() if arg is None else f(arg)}
        except (magpiedb.MagpieError, ValueError, TypeError) as e: r = {"err": str(e)}
        out.write(json.dumps(r, ensure_ascii=False) + "\n")
