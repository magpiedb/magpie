"""python3 cost.py <b4-*.jsonl>...: USD per 30 days of the PUT requests, if writes never stop. From the status `wire.put`
between the first look after a minute and the last look (the uploads of the start are left out). S3 Standard, us-east-1."""
import json, sys

PUT_LIST = 0.005 / 1000
MONTH = 30 * 86400
for name in sys.argv[1:]:
    print(name)
    for r in map(json.loads, open(name)):
        (t0, u0, f0, _, p0, _), (t1, u1, f1, _, p1, _) = r["marks"][1], r["marks"][-1]
        print(f"  {r['case']:9} interval {r['interval']}, a write every {r['writes_every_s']} s: {p1 - p0} PUT, {f1 - f0} files, "
              f"{u1 - u0} uploads in {t1 - t0} s = {(f1 - f0) / (u1 - u0):.1f} files per upload, "
              f"{(p1 - p0) / (t1 - t0) * MONTH * PUT_LIST:.1f} USD per 30 days")
print("a read-only server, one LIST per refresh (arithmetic)")
for s in (5, 30):
    print(f"  --s3-refresh {s}s: {86400 // s} LIST a day, {MONTH / s * PUT_LIST:.2f} USD per 30 days")
