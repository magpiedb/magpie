# The trial program of the tight pack (ANU-157)

**Not for `main`.** This folder is on the work branch of the tight pack only. It leaves before a merge.

- The design and the file format: `crates/core/docs/pack-design.md` (section 3 is the format, version 1).
- `writer.py`: a second writer, made from the format page alone. `python3 writer.py cases <folder>` writes the crafted files.
- `spec.py`: a second reader, made from the format page alone.
- `src/`: the trial in Rust. `synth.rs` has the hard cases of made-up stores. Copy the cases, not the code.

The trial was built against the engine of main `40b82acd`. It is a reference to read. Nobody needs to build it.
- The files `REPORT-0.md`, `REPORT-0B.md` and `REPORT-0C.md` that the design names are outside the repo until the merge.
