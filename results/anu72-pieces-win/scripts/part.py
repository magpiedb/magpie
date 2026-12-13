import sys,os,random,json,zlib
a,b,n,shuf=sys.argv[1:5]; os.makedirs(b,exist_ok=True); n=int(n)
import re
L=[]
for l in open(a+"/spans.ndjson","rb"):
    t=json.loads(l); t=t.get("trace_id") or t.get("traceId")
    if zlib.crc32(t.encode())%n==0: L.append(l)
if shuf=="1": random.Random(5).shuffle(L)
open(b+"/spans.ndjson","wb").writelines(L); print(b,len(L),sum(map(len,L)))
