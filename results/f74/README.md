# F74: the id word lists and Experiment B, offline (ANU-72)

Bytes and counts only, no times, no text (the sample words of W are kept as hashes). The findings: `docs/FINDINGS.md` F74.

| file | what |
|---|---|
| `parts-<set>-on.json` | `disk::parts` right after the load (schema 12, pieces on, zstd9-b1048576) |
| `idlists-<set>-on.json` | `disk::idlists`: the id fields of the span index in other forms (bytes per field, per real segment summed), spans per trace, the store's own id fields of both indexes |
| `shared-w-<set>-on.json` | `disk::shared_w`: today's W, H1 (per trace and hour, exact membership), H2 (per pointed piece), the check that H2 covers W, read counts for sample words |
| `table.py` -> `TABLES.md`, `summary.json` | the tables of F74 |
| `run.sh` | the run: load, parts, idlists, shared_w, the store deleted |
