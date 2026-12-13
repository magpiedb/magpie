"""a table: per set the sides (rows of pwx.py), L of each side over L of 'off' with the same batch"""
import json,sys,collections
r=[json.loads(l) for l in open(sys.argv[1])]
t=collections.OrderedDict()
for x in r: t.setdefault(x["set"],{})[x["side"]]=x["L"]
cols=sorted({x["side"] for x in r},key=lambda s:(s.split("@")[0],int(s.split("@")[1]) if "@" in s else 0))
print(f"{'set':24}"+"".join(f"{c:>11}" for c in cols))
for s,v in t.items():
    print(f"{s:24}"+"".join((f"{v[c]/1e6:11.2f}" if c.startswith("off") else f"{v[c]/v['off'+(c[c.index('@'):] if '@' in c else '')]:11.4f}") if c in v else " "*11 for c in cols))
