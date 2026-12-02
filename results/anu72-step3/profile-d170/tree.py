import re, sys
f, want, mincount, maxdepth = sys.argv[1], sys.argv[2], int(sys.argv[3]), int(sys.argv[4])
line_re = re.compile(r'^(\s*[+!:| ]*)(\d+) (.+?)(?:  \(in [^)]*\))?(?: \+ \d+)?(?:  \[0x[0-9a-f,]+\])?\s*$')
on = False
base = None
for raw in open(f, errors='replace'):
    m = re.match(r'^\s{4}(\d+) (Thread_\d+.*)$', raw.rstrip('\n'))
    if m:
        on = want in m.group(2); continue
    if not on: continue
    m = line_re.match(raw.rstrip('\n'))
    if not m: 
        if raw.strip()=='' : on=False
        continue
    depth = len(m.group(1)); n = int(m.group(2))
    if base is None: base = depth
    d = (depth - base)//2
    if n >= mincount and d <= maxdepth:
        sym = re.sub(r'::h[0-9a-f]{16}', '', m.group(3))
        print(f"{'  '*d}{n} {sym[:150]}")
