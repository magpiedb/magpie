# bench: zstd dictionaries

Read with `bench/AGENTS.md` ("Disk measurements") before you measure or change a dictionary of the doc store.

- A zstd dictionary SMALLER than about 256 KiB made blocks of 1 MiB larger, not smaller (16 KiB: +5 to +7%), with python-zstandard (zstd 1.5.6) and the zstd CLI 1.5.7 alike (`results/disk-nonrepeat/dict-probe-small-on.json`). A dictionary pays on 1 MiB blocks only from 256 KiB up; on small blocks it pays at every size.
- `results/dict-levels/dict_levels.py` reads the REAL blocks of the span `.store` files (it walks the zstd frames; they add up to the store's block bytes exactly) with `disk::keys` for the trace-hour of each document (F73). On the real blocks a 1 MiB dictionary saves 11.1% (`small`) and 7.3% (`real-wildchat`) at level 9, and level 6 with it is smaller than level 9 alone; level 3 never is. A precomputed dictionary and one given per block give the same bytes.
