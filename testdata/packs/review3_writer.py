"""A second WRITER, made from section 2 of REPORT-0B.md (format 1, layout B: no parts 7 to 10).
python3 writer.py <out folder>   writes one folder for each case, each with 0.pack. Made-up text only."""
import os, struct, sys, zlib
from compression import zstd

def v(n, pad=0):  # varint; pad > 0 adds over-long bytes
    out = bytearray()
    while True:
        b = n & 127; n >>= 7
        if n or pad: out.append(b | 128)
        else: out.append(b); return bytes(out)
        if not n and pad:
            for _ in range(pad - 1): out.append(128)
            out.append(0); return bytes(out)
def zig(n): return (n << 1) ^ (n >> 63)
def crc(b): return zlib.crc32(b)
def pack(b, d=None): return zstd.compress(b, level=19, zstd_dict=d)

def build(case):
    start = b' the quick brown fox jumps over the lazy dog. '
    if case == 'start-magic': start = bytes([0x37, 0xA4, 0x30, 0xEC]) + start
    if case == 'start-empty': start = b''
    if case == 'start-trained':
        t = zstd.train_dict([(b'hello world %d the quick brown fox %d jumps over. ' % (i, i * 7)) * 3 for i in range(2000)], 1024); start = t.dict_content
    d = (t if case == 'start-trained' else zstd.ZstdDict(start, is_raw=True)) if start and case != 'start-magic' else None
    # one run, three rows. Row 1 shares a start of row 0; row 2 shares a start of row 1.
    in0 = b'hello world. the quick brown fox'
    cut1 = len(b'hello world. ')            # right after a plain sign (the space)
    if case == 'cut-in-word': cut1 = len(b'hello wor')   # in the middle of a word
    rest1 = b'jumps over' if case != 'cut-in-word' else b'm hole'
    in1 = in0[:cut1] + rest1
    in2 = in1 + b' again'                    # the whole of in1 is shared: no plain sign at its end
    cut2 = len(in1) if case == 'cut-whole-not-equal' else len(in1[:cut1])
    if case != 'cut-whole-not-equal': in2 = in1[:cut1] + b'again'
    outs = [b'yes', b'', b'no']
    rests = [in0, rest1, in2[cut2:]]
    heads = v(0) + v(len(rests[0])) + v(len(outs[0]))
    heads += v(1) + v(len(in0) - cut1) + v(len(rests[1])) + v(len(outs[1]))
    heads += v(1) + v(len(in1) - cut2) + v(len(rests[2])) + v(len(outs[2]))
    mask = 0x80 if case == 'mask-bit-7' else 0
    rest_bytes = b''.join(rests)
    lead = v(len(heads), 2 if case == 'long-varint-frame' else 0)
    frame = bytes([mask]) + lead + v(len(rest_bytes)) + heads + rest_bytes + b''.join(outs)
    if case == 'frame-tail': frame += b'x'
    zframe = pack(frame, d)
    if case == 'two-zstd-frames-in-frame': zframe += pack(b'', d)
    frames = zframe
    # the directory
    rows_v = v(3, 1) if case == 'long-varint' else (b'\x83' + b'\x80' * 8 + b'\x7e' if case == 'varint-10-high' else v(3))
    directory = v(len(zframe)) + v(len(frame)) + v(2 if case == 'empty-run' else 1) + v(zig(1000)) + v(5) + struct.pack('<I', crc(zframe))
    directory += rows_v + v(0)
    if case == 'empty-run': directory = directory[:-len(rows_v + v(0))] + v(0) + v(0) + v(3) + v(0)
    if case == 'directory-tail': directory += b'\0'
    # list 1: words of all the texts, one page
    words = sorted({w for t in (in0, in1, in2, *outs) for w in t.replace(b'.', b' ').split()})
    if case == 'words-not-in-order': words = words[::-1]
    names, s1, before = b'', b'', b''
    for w in words:
        same = 0
        while case != 'words-not-in-order' and same < min(len(w), len(before)) and w[same] == before[same]: same += 1
        names += v(same) + v(len(w) - same) + w[same:] + v(1 * 2 + (1 if case == 'all-common' else 0)); before = w
        s1 += v(0)
    s2 = v(0) * len(words)                   # ENDS = 0: all rows of the run (not true for every word; the reader cannot know)
    rows = s1 + s2
    if case == 'names-tail': names += b'\0'
    zn, zr = pack(names), pack(rows)
    first = words[0] if case != 'first-key-wrong' else b'zzzz'
    table = v(1) + v(0) + v(len(first)) + first + v(0) + v(len(zn)) + v(len(names)) + v(len(zr)) + v(len(rows)) + v(len(s1)) + v(len(s2)) + struct.pack('<II', crc(zn), crc(zr))
    if case == 'table-tail': table += b'\0'
    zstart = pack(start)
    if case == 'two-zstd-frames-in-start': zstart += pack(b'')
    parts = {1: (frames, 0), 2: (zstart, len(start)), 3: (pack(directory), len(directory)), 4: (pack(table), len(table)), 5: (zn, 0), 6: (zr, 0)}
    if case == 'start-not-packed': parts[2] = (start, 0)
    if case == 'unknown-skip-part': parts[11] = (b'later', 0)
    if case == 'unknown-part': parts[12] = (b'later', 0)
    if case == 'key-pages-variant-2':
        t = v(0) + v(2); parts[7] = (pack(t), len(t)); parts[8] = (b'', 0); parts[9] = (b'', 0)
    file_order = [1, 5, 6, 2, 4, 3] + [k for k in parts if k > 6]
    foot_order = sorted(parts) if case == 'footer-by-kind' else file_order
    body, place = b'', {}
    for k in file_order: place[k] = len(body); body += parts[k][0]
    schema = 16 if case == 'schema-16' else 15
    foot = struct.pack('<IIIIQIIIII', 1, schema, 1, 0, 0, 1, 3, 2 if case == 'empty-run' else 1, 1, len(parts))
    for k in foot_order:
        flags = 1 if k in (7, 8, 9, 10, 11) else 0
        if case == 'flag-bit-1' and k == 3: flags |= 2
        if case == 'flag-skip-on-frames' and k == 1: flags |= 1
        foot += struct.pack('<HHIQQQ', k, flags, crc(parts[k][0]), place[k], len(parts[k][0]), parts[k][1])
    return body + foot + struct.pack('<II', len(foot), crc(foot)) + b'MAGPACK\0'

CASES = ['base', 'footer-by-kind', 'long-varint', 'long-varint-frame', 'varint-10-high', 'flag-bit-1', 'flag-skip-on-frames', 'mask-bit-7', 'cut-in-word',
         'cut-whole-not-equal', 'words-not-in-order', 'first-key-wrong', 'all-common', 'start-magic', 'start-empty', 'start-not-packed', 'unknown-skip-part',
         'unknown-part', 'key-pages-variant-2', 'schema-16', 'frame-tail', 'two-zstd-frames-in-frame', 'two-zstd-frames-in-start', 'empty-run', 'directory-tail', 'names-tail', 'table-tail', 'start-trained']
if __name__ == '__main__':
    for c in CASES:
        os.makedirs(f'{sys.argv[1]}/{c}', exist_ok=True)
        open(f'{sys.argv[1]}/{c}/0.pack', 'wb').write(build(c))
    print(len(CASES), 'cases')
