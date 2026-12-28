# Requests of a cold text count on a bucket in memory

Counts, not times. Made-up text; 3 segments of 60 spans; the bucket is the one in memory of the tests of `crates/s3`. No network.

- `before.txt`: `main` at 07c4f4e. `after.txt`: with the change (F220).
- `after-f205.txt`: the change and F205 together (7ae46882). These lines do not have `blocks`.
- `*-attributes.txt`: the same, and each span also has 400 words in `attributes`.

One line is one question on an empty cache:

- `pieces=<option> b<block size> c<limit of the cache>` and the question (`+trace`: with a trace id too).
- `cold`: the first count. `warm`: the same count again. `list`: the first page of 2 rows, on a new empty cache.
- `n`: the answer. `req`: requests. `blocks`: blocks fetched.

The test `a_cold_text_count_reads_the_word_lists_of_a_segment_with_one_request` (`crates/s3/src/reader.rs`) makes the same store and holds limits of these counts: `cargo test --release -p magpie-s3 --lib cold_text`.

The test prints no line of these files. The program that wrote them is not in the repository.
