"""F71: a check of dict.py on 30 TEST blocks of 1 MiB (small, pieces on): python-zstandard (zstd 1.5.6) against the zstd CLI
(1.5.7) with the same dictionary, and the dictionary as raw content or with parameters for a 1 MiB input. Output:
dict-probe-small-on.json (bytes only). Usage: python -I dict_probe.py <work dir of disk::docs>"""
import os, random, subprocess, sys, tempfile
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import zstandard as zstd
import dict as D
segs = D.read_docs(sys.argv[1] + '/spans.docs')
train = [d for s in segs for (n,h,d) in s if D.is_train(n,h)]
test = [[d for (n,h,d) in s if not D.is_train(n,h)] for s in segs]
blks = D.blocks(test, 1<<20)[:30]
rnd = random.Random(1); pool = train[:]; rnd.shuffle(pool)
plain = sum(len(zstd.ZstdCompressor(level=9).compress(b)) for b in blks)
print('blocks', len(blks), 'plain', plain)
for size in (16384, 262144):
    samples, tot = [], 0
    for d in pool:
        if tot >= 100*size: break
        samples.append(d); tot += len(d)
    td = zstd.train_dictionary(size, samples, level=9, threads=4)
    raw = td.as_bytes()
    a = sum(len(zstd.ZstdCompressor(level=9, dict_data=zstd.ZstdCompressionDict(raw)).compress(b)) for b in blks)
    # the same dictionary as raw content only (no entropy tables, no "zstd dict" header)
    rc = zstd.ZstdCompressionDict(raw, dict_type=zstd.DICT_TYPE_RAWCONTENT)
    b_ = sum(len(zstd.ZstdCompressor(level=9, dict_data=rc).compress(b)) for b in blks)
    # explicit parameters for 1 MiB input at level 9
    p = zstd.ZstdCompressionParameters.from_level(9, source_size=1<<20)
    c = sum(len(zstd.ZstdCompressor(compression_params=p, dict_data=zstd.ZstdCompressionDict(raw)).compress(b)) for b in blks)
    # the zstd CLI 1.5.7 on the same blocks
    with tempfile.TemporaryDirectory() as t:
        open(t+'/d','wb').write(raw)
        cli = 0
        for i,b in enumerate(blks):
            open(t+'/b','wb').write(b)
            out = subprocess.run(['zstd','-q','-9','-c','-D',t+'/d',t+'/b'],capture_output=True).stdout
            cli += len(out)
        cliplain = 0
        for b in blks:
            open(t+'/b','wb').write(b)
            cliplain += len(subprocess.run(['zstd','-q','-9','-c',t+'/b'],capture_output=True).stdout)
    print(size, 'dict bytes', len(raw), 'py default', a, 'raw-content', b_, 'py params from_level(src 1MiB)', c, 'cli plain', cliplain, 'cli dict', cli)
