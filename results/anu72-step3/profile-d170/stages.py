import re, sys, collections, json
line_re = re.compile(r'^(\s*[+!:| ]*)(\d+) (.+?)(?:  \(in [^)]*\))?(?: \+ [\d,.]+)?(?:  \[0x[0-9a-f,.]+\])?\s*$')
IDLE = ('semaphore_wait_trap', '__psynch_cvwait', '__ulock_wait', 'kevent', 'mach_msg2_trap', '__workq_kernreturn', '__semwait_signal', 'swtch_pri', 'thread_suspend', '_pthread_join', '__wait4')
# (stage, keys): the innermost frame of the stack that matches a key names the stage.
STAGES = [
    ('caller: parse JSON (bench)', ['serde_json2de']),
    ('caller: log record', ['Store6record', 'Wal6encode']),
    ('caller: cut (tokenize, piece ends)', ['Cutter3cut']),
    ('caller: hash of pieces', ['PieceHasher', '7PieceId']),
    ('caller: to_doc rest', ['Fields6to_doc']),
    ('caller: prepare_spans rest', ['prepare_spans']),
    ('writer: plan, tokenize for W/stitches', ['plan4plan|tokenizer']),
    ('writer: plan, word sets (BTree, memcmp)', ['plan4plan|btree', 'plan4plan|memcmp', 'plan4plan|DYLD-STUB$$memcmp']),
    ('writer: plan, string clone/alloc/free', ['plan4plan|clone', 'plan4plan|malloc', 'plan4plan|free', 'plan4plan|xzm']),
    ('writer: plan, rest', ['plan4plan']),
    ('writer: put_texts', ['9put_texts']),
    ('writer: rebuild', ['Writer7rebuild']),
    ('writer: commit', ['Writer6commit', 'commit_inner']),
    ('writer: apply rest', ['Writer5apply']),
    ('tantivy: index threads', ['T@thrd-tantivy-index']),
    ('tantivy: merge threads', ['T@merge_thread']),
    ('tantivy: segment updater', ['T@segment_updater']),
]
def stage_of(thread, stack_syms):
    for name, keys in STAGES:
        for k in keys:
            if k.startswith('T@'):
                if k[2:] in thread: return name
                continue
            if '|' in k:
                a, b = k.split('|')
                # a frame with a, and below it (innermost side) a frame with b
                ia = [i for i, s in enumerate(stack_syms) if a in s]
                if ia and any(b in s for s in stack_syms[ia[-1]:]): return name
                continue
    # innermost single-key match
    best = None
    for name, keys in STAGES:
        for k in keys:
            if k.startswith('T@') or '|' in k: continue
            idx = [i for i, s in enumerate(stack_syms) if k in s]
            if idx and (best is None or idx[-1] > best[0]): best = (idx[-1], name)
    return best[1] if best else None
def analyze(f):
    res = collections.Counter(); idle = collections.Counter(); totals = {}
    thread = None; nodes = []
    def flush():
        # nodes: list of (depth, count, sym); compute self counts with a stack
        st = []
        for i, (d, n, s) in enumerate(nodes):
            while st and st[-1][0] >= d: st.pop()
            st.append((d, n, s, i))
            nodes[i] = (d, n, s, [x[2] for x in st])
        for i, (d, n, s, stack) in enumerate(nodes):
            child = 0
            for j in range(i + 1, len(nodes)):
                if nodes[j][0] <= d: break
                if nodes[j][0] == min(x[0] for x in nodes[i+1:j+1]): pass
            # children: the next nodes with depth == the smallest depth below d until depth <= d
            kids, j, cd = 0, i + 1, None
            while j < len(nodes) and nodes[j][0] > d:
                if cd is None: cd = nodes[j][0]
                if nodes[j][0] == cd: kids += nodes[j][1]
                elif nodes[j][0] < cd: cd = nodes[j][0]; kids += nodes[j][1]
                j += 1
            self_n = n - kids
            if self_n <= 0: continue
            if any(w in s for w in IDLE):
                idle[thread_class(thread)] += self_n; continue
            st_name = stage_of(thread, stack)
            res[st_name or ('other: ' + thread_class(thread))] += self_n
    def thread_class(t):
        for k in ['main-thread', 'magpie-writer', 'thrd-tantivy-index', 'merge_thread', 'segment_updater', 'magpie-search']:
            if k in t: return k
        return 'other thread'
    for raw in open(f, errors='replace'):
        raw = raw.rstrip('\n')
        m = re.match(r'^\s{4}(\d+) (Thread_\d+.*)$', raw)
        if m:
            if thread is not None: flush()
            thread = m.group(2); nodes = []; totals[thread] = int(m.group(1)); continue
        if raw.startswith('Total number in stack') or raw.startswith('Sort by top of stack'):
            if thread is not None: flush(); thread = None
            continue
        if thread is None: continue
        m = line_re.match(raw)
        if m: nodes.append((len(m.group(1)), int(m.group(2)), m.group(3)))
    if thread is not None: flush()
    return res, idle
out = {}
for f in sys.argv[1:]:
    res, idle = analyze(f)
    out[f] = (res, idle)
    print(f, 'busy samples', sum(res.values()))
names = sorted({k for r, _ in out.values() for k in r}, key=lambda k: -max(r[k] for r, _ in out.values()))
print('| stage | ' + ' | '.join(f.split('/')[-1].replace('.sample.txt','') for f in out) + ' |')
for k in names:
    print(f'| {k} | ' + ' | '.join(str(r[k]) for r, _ in out.values()) + ' |')
