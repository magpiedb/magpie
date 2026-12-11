#!/usr/bin/env python3
"""ANU-89: what a perf.data file holds, without perf (it reads the header and the records of the data section).

    python3 -I results/anu89-aws-2026-12-11/perf_samples.py <perf.data> ...

For each file: the size of its data section, the count of each record type (9 = PERF_RECORD_SAMPLE) and the process
names of its COMM records (type 3). Format: tools/perf/Documentation/perf.data-file-format.txt of the Linux source.
"""
import collections
import os
import struct
import sys

for f in sys.argv[1:]:
    b = open(f, "rb").read()
    assert b[:8] == b"PERFILE2", f
    data_offset, data_size = struct.unpack("<QQ", b[40:56])
    p, types, comms = data_offset, collections.Counter(), set()
    while p < data_offset + data_size:
        t, _misc, size = struct.unpack("<IHH", b[p:p + 8])
        if size == 0:
            break
        types[t] += 1
        if t == 3:
            comms.add(b[p + 16:p + size].split(b"\0")[0].decode(errors="replace"))
        p += size
    print(f"{os.path.basename(f)}\tdata section {data_size} bytes\tsamples {types.get(9, 0)}\t"
          f"records {dict(sorted(types.items()))}\tprocesses {sorted(comms)}")
