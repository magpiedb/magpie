# A zstd dictionary at levels 3, 6, 9 on the real doc store blocks (F73, ANU-72)

Offline: no codec is built and no store changes. Bytes, counts and hashes; the speeds are CPU time on a machine that
another builder shared, a DIRECTION only. No text and no dictionary is written anywhere (the dictionaries live in
memory; the stores are deleted by `run.sh`). The findings: `docs/FINDINGS.md` F73.

| file | what |
|---|---|
| `parts-<set>-on.json` | `disk::parts` right after the load (schema 12, `main` 8d535bf, pieces on, zstd9-b1048576) |
| `levels-<set>-on.json` | `dict_levels.py`: the real blocks of the span `.store` files, the split by trace-hour, each arm (level, dictionary) with bytes, net savings, the implied whole store and speeds |
| `load-probe-small-on.json` | `load_probe.py`: a precomputed dictionary against the raw dictionary given per block: the same bytes |
| `TABLES.md` | `table.py` |

Run: build `magpie-bench` and the test binary of `magpiedb` on the code, copy both to `/tmp/magpie-dict-levels`
(`magpie-bench`, `magpiedb-tests`), make `/tmp/magpie-dict-venv` with `zstandard==0.23.0`, then
`results/dict-levels/run.sh small real-wildchat` and `python3 results/dict-levels/table.py`.
