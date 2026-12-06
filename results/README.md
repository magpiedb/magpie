# results

The raw files behind the numbers of `docs/FINDINGS.md`. Each finding (F1, F2, ...) names its files. The files are a record of a run: nobody edits them by hand.

## The split of 2026-12-06

On 2026-12-06, after commit `e8a12e15dd33` of `main`, the maintainers moved what a launch does not need to a private repo. In this folder, a script made the same changes in every file, and no number changed:

- The home folder and the machine's name in paths and logs, and the name of a test bucket, are replaced: `~` for the home folder, `build-mac` for the machine, `magpie-s3-test-bucket` for the bucket (248 files).
- In the result files of the real data sets (`real-wildchat`, `real-swe-smith`, `real-lmcache`), a search word that was written as text is now `sha256:` and the first 16 hex digits of its SHA-256, the rule of `bench/magpie/pieces-scrub.mjs` (27 words). The counts are the same.

The git history of this repo still has every file as it was before these changes.
