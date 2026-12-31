# Design: the tight pack for old runs. Revision 4

**For the builders of the product code (Linear ANU-157).** This page stands alone. It takes the place of revision 3.
Revision 2 is `DESIGN-PACK.md`, kept as it was. Date: 2026-12-28. Engine: main `40b82acd`, schema 14.

Gates 1 to 10 of section 13 are built: the product has the packs since the format step (format 15, `docs/PLAN.md`
D-pack-fs-1 to D-pack-fs-11, F231). The feature is off by default.

The file format was proven first in a trial program, `pack-trial/` (`REPORT-0.md`, `REPORT-0B.md`, `REPORT-0C.md`). The
trial is not in the repo any more; its `spec.py` and `writer.py` are in `testdata/packs/`. Section 3 is the format, and it is the only copy of that page.

**How to read a claim.** A number has its source next to it. "Proposal" = nobody built it. "OPEN" = nobody knows yet.
Code places (`store.rs:3420`) are of main `40b82acd`.

## 0. What is new

### 0.1 Revision 4: gate 0 was run

**Source of every number of 0.1:** gate 0, one laptop, one run, synthetic and real sets, by the main session. Its raw
files are not on this branch. The run: 936 questions on 4 sets, layout C, the live store next to it.

| what | result |
|---|---|
| wrong answers | 0 |
| cells over a worst limit | none |
| size against raw text, the two all-old sets | 109.9x and 91.2x. The line is 88x |
| cells over the MEDIAN limit | on two sets: 10 of 204 and 20 of 204 |
| highest median of a family on these two sets | 39 ms and 49 ms |
| the median limits of revision 3 | 10 ms for the newest 50, 20 ms for a count and a trace list |
| the 30 failing cells against the live store | in 26 the pack was faster, 1.2 to 8 times. In 4 it was slower, by 6 to 10 ms |
| time of all questions | packs 4.8 to 20.1 s, live store 20.8 to 85.6 s |

**Where the time went:**

- `contains` reads all the words of every pack and many row lists.
- "Newest 50" asks the packs one after the other.
- Live rows next to packs cost 8 to 12 ms for each `contains`.

**The owner's rule for the product:** a query that a user waits for passes when it is under 100 ms, or when it
takes at most 1.2 times the time without the feature.

**The decision:**

1. The format and layout C stay. Section 3 does not change.
2. The stop rule of gate 0 changes (section 13).
3. The ORDER of the search changes in two places: (a) several packs are asked at once while nothing is found, (b)
   the live rows are asked at the same time as the packs. Section 8.7, gates 6 and 7.
4. Gate 10 keeps "the rules of gate 0". So a new timed run must prove the two changes.

| what | revision 3 | now | where |
|---|---|---|---|
| Times | not known | gate 0 was run: the table above | 0.1 |
| Stop rule of gate 0 | a median limit of 10 ms and 20 ms | a median of 50 ms, and a family over the old limit must not lose more than 10 ms against the live store | 13 |
| Order of the search | the packs one after the other, then the live rows | several packs at once, the live rows at the same time | 8.7 |
| Gate 6 | one gate | 6a: the search inside packs, a library with no store. 6b: the store part | 13 |

**Not changed by revision 4:** sections 1, 3 to 7 and 9 to 11. No time of the two changes is measured yet.

### 0.2 Revision 3 against revision 2

| what | revision 2 | now | where |
|---|---|---|---|
| Format | a sketch | the full page, version 1, after three reviews | section 3 |
| Lists | word -> frames | word -> rows; lists 2 to 8 of common keys with their exact rows (layout C) | 3.7 |
| Store schema number | one number | a list of numbers that a reader takes | 3.12 |
| One trace, one commit | "one pack = one commit" and "at most 8,000 spans a commit" | one pack = one commit. The limit of 8,000 is gone, because the writer gets a ready segment | 5.4 |
| Check before a publish | the rows | the rows, the lists, the blocks, the frame times and the masks | 5.3 |
| Pieces ("store once") | one line | every step, with a test for each | section 6 |
| `contains`, `prefix` over several words | "a pack never refuses" | a work limit, with a clear error | 8.4 |
| Spans that were replaced | "packed again later" | the normal rule for a candidate | 5.1 |
| Row to document | open | two columns on disk, no table at the open | 4, 8.5 |
| Previews of a page | two short texts for each run | none in version 1, measured first | 7.3 |

**Rules that gate 0 taught us.** They hold everywhere below:

1. The reference (pack, row) of a document comes from the exact source document that gave the row. Never look it up again by
   id and time: two copies of a span can have the same ones.
2. Never publish a row that has no document, unless its run was deleted or a newer copy of the span exists.
3. Packed and live traces join by trace NUMBER. The trace id is only for people.
4. A delete by a filter that stands in the write log is planned again at a replay. So it must give the same answer with
   packs and with no packs.
5. A lost or damaged pack is an error of the call. It is never an empty text, also under `not`.

## 1. The idea in five lines

- The FACTS of an old span stay in the span index: ids, times, tokens, cost, error, attributes, events.
- Only its TEXT (`input`, `output`) moves out of the span index into a pack file.
- Its document gets two numbers in place of the text: the pack, and the row in it.
- So filters, sums, joins, summaries, sessions, scores and deletes go on as they are.
- There is no second database, and no rule "the new copy hides the old copy". A trace can have packed and live spans.

## 2. The numbers behind the decisions

| raw / stored | `swe` | `lmcache` | source |
|---|---|---|---|
| live store today, pieces on | 25.5x | 29.9x | REPORT-0B, section 3 |
| packs, layout C, all traces packed | 91.16x | 109.91x | the same |
| packs, layout C, newest 10% of the traces live | 72.26x | 85.46x | the same |
| packs, layout C, 1 span in 200 written again | 79.25x | 91.36x | the same |

- `wildchat` (short chats that share little): 2.51x, live 1.78x. A pack does not help such data much.
- The goal is 88x with everything old. `swe` allows 143.70 MB for it and needs 138.72 MB, so 4.98 MB are left.
- **Why layout C.** All counts of 936 questions on `swe` open 130,373 frames in C, 216,065 in A, 996,577 in B. A and C have
  nearly the same size (REPORT-0B, sections 3 and 4).
- **The times** of the trial are known since revision 4: section 0.1. The two changes of 8.7 are not timed: gate 10.

## 3. The format, version 1

**This section is enough to write a file and to read one.** A second reader (`testdata/packs/spec.py`) and a second writer
(`writer.py`) are made from it. What only the tokenizer knows, the words of a text, is not here: 3.12.

### 3.1 Words and signs

- **Row:** the input and the output of one stored span. **Run:** rows of one trace that stand together. A trace has one
  run or more in a pack.
- **Frame:** some whole runs, packed together. **Key:** a word, or two common keys that follow each other.
- **Common key:** a key that the writer marked as common. Lists of longer keys are built from common keys only.
- `v` = a varint: 7 bits in a byte, the low bits first, bit 7 = "more bytes follow". A number of 64 bits, at most 10 bytes.
- **A varint has one form, the shortest.** The last byte is 0 only for the number 0. A 10th byte is 1.
- `u16`, `u32`, `u64` = little-endian. `zigzag(n)` = `(n << 1) ^ (n >> 63)` for a signed number.
- `crc` = the CRC-32 of zlib (`crc32fast` in Rust, `zlib.crc32` in Python), a `u32`, of the bytes as they are in the file.
- **Packed block** = exactly one zstd frame, no skippable frame, no dictionary id in its header. The header may leave out the
  content size. The compression level is free (the trial: 19).
- All numbers of rows, runs, frames and common keys start at 0.

### 3.2 The file

`part, part, .. , footer, tail`. The first part starts at byte 0. There is no gap and no other byte.

| | bytes |
|---|---|
| tail, the last 16 bytes | `u32` length of the footer, `crc` of the footer, the 8 bytes `MAGPACK\0` |
| footer, 44 bytes, then 32 for each part | `u32` format = 1; `u32` schema; `u32` tokenizer; `u32` start text place = 0; `u64` pack id; `u32` generation; `u32` rows; `u32` runs; `u32` frames; `u32` number of parts |
| each part in the footer | `u16` kind; `u16` flags; `crc` of the part; `u64` place; `u64` length; `u64` plain bytes (0 = the part is not one packed block) |

- **The footer names the parts in the order of the file.** The place of a part is the place of the one before plus its length.
  The first place is 0. The last part ends where the footer starts.
- **Any order of the kinds is right.** A reader finds a part by its kind.
- **Write them in this order:** FRAMES, WORD_NAMES, WORD_ROWS, KEY_NAMES, KEY_ROWS, KEY_PAGES, BLOCKS, START, WORD_PAGES,
  DIRECTORY. Then one read of the file end has all that an open needs (good for S3).
- Flag bit 0 = SKIP: a reader that does not know this kind may go on. A reader refuses every other flag bit.
- Two parts of one kind are refused. An unknown kind with no SKIP flag is refused.

| kind | part | SKIP | one packed block | what it holds |
|---|---|---|---|---|
| 1 | FRAMES | no | no | the frames, each one packed block with the start text as its dictionary |
| 2 | START | no | yes | the start text |
| 3 | DIRECTORY | no | yes | the frames and the runs |
| 4 | WORD_PAGES | no | yes | the table of the pages of list 1 |
| 5 | WORD_NAMES | no | no | pages: the words |
| 6 | WORD_ROWS | no | no | pages: the rows of the words |
| 7 | KEY_PAGES | yes | yes | the tables of the pages of lists 2, 3, .. |
| 8 | KEY_NAMES | yes | no | pages: the longer keys |
| 9 | KEY_ROWS | yes | no | pages: the rows of the longer keys |
| 10 | BLOCKS | yes | yes | the popular blocks |

- Parts 1 to 6 are always there, also when they are empty. Parts 7, 8 and 9 come together or not at all. Part 10 is optional.
- An empty part that is not a packed block has 0 bytes.

### 3.3 The start text

- Each frame is packed with the start text as RAW content of a zstd dictionary (`ZSTD_dct_rawContent`).
- **It must not begin with `37 A4 30 EC`.** zstd reads such bytes as a dictionary that it made itself. A writer never makes
  one, and a reader refuses it.
- An empty start text is right. Then the part is one packed block of 0 plain bytes, and the frames have no dictionary.
- What is in it is free. The trial: at most 4 MiB and 1/16 of the new text, in pieces of about 32 KiB from frames spread over
  the pack.

### 3.4 The directory

- For each frame: `v` packed bytes, `v` plain bytes, `v` runs (1 or more), `v` zigzag(earliest start less the one of the frame
  before; the first: less 0), `v` latest start less the earliest, `crc` of the packed frame.
- Then for each run: `v` rows (1 or more), `v` the row in the run where its MAIN TREE starts (3.5).
- The packed bytes of all frames fill the part FRAMES. The runs of all frames are the runs of the footer, and their rows are
  the rows of the footer. Nothing follows.
- The sums of times wrap at 64 bits. Times are ms since 1970, also negative.
- **The two times enclose the start of every row that has a document.** Wider is right and costs time. Narrower gives wrong
  answers. A frame with no such row can have any times.
- Row numbers go through the whole pack, in the order of frames and runs.
- **There is no trace number and no document number in the file.** The trace of a run comes from a live document of the run.

### 3.5 A frame

Plain bytes: `1 byte mask, v bytes of the heads, v bytes of the rests, heads, rests, outputs`. The outputs go to the end.

- **Heads**, for each row of each run: `v` d; only when d > 0 also `v` cut; `v` bytes of the row's own rest of the input; `v`
  bytes of the output.
- d = 0: the input is the rest alone. d > 0: the input is a SHARED PART and then the rest. The shared part is the input of
  row (this one - d) of the same run, without its last `cut` bytes.
- **The shared part ends in one of three ways:** it is empty; or its last byte is a PLAIN sign; or it is the whole earlier input
  and the rest is empty (two equal inputs).
- A PLAIN sign is an ASCII byte that is no letter, no digit and no backslash. So no word goes over the place of a cut. This
  rule carries the whole search.
- Rests and outputs are UTF-8, and every piece starts and ends between two characters.
- **A tree** starts at each row with d = 0. The main tree is the last one: it starts at the last row with d = 0. The directory
  says the same number, and a reader compares both.
- **The mask** says that a text of the frame has ß or ẞ (1), İ (2), or the Kelvin sign U+212A (4). A bit too many costs time.
  A bit too few gives wrong answers. A reader refuses the bits 8 to 128.

The order of the rows in a run is free. Only the size depends on it. The trial: each tree from its root down; of two rows
below one row the one that shares more comes first; the largest tree comes last.

### 3.6 Tables of pages

A list is cut into pages. Each page has two packed blocks: its names (part 5 or 8) and its rows (part 6 or 9).

- A table: `v` number of pages, then for each page: its first key; `v` common keys in the pages of this list before it; `v`
  packed and `v` plain bytes of the names; `v` packed and `v` plain bytes of the rows; `v` length of stream 1; `v` length of stream
  2; `crc` of the names; `crc` of the rows.
- **The first key** in list 1: `v` 0, `v` bytes, the bytes. In a list n ≥ 2: `v` x, `v` y. These are the same bytes as the start of
  the page of names.
- WORD_PAGES is the table of list 1. KEY_PAGES is `v` number of lists, `v` 1, then the tables of list 2, 3, .. in that order.
- The blocks of the pages follow each other in their part with no gap, in the order of the tables. They fill the part.
- The second number of KEY_PAGES: 1 = this page. A reader that finds another number leaves parts 7 to 9 out, and its answers
  stay right. (0 was the trial layout A. Product code never needs to read it.)
- A list with no key has 0 pages. A page has 1 key or more. No key is in two pages.

### 3.7 The keys

| | a page of names, for each key |
|---|---|
| list 1 | `v` bytes that are the same as at the start of the word before it on the page; `v` more bytes; these bytes; `v` runs * 2 + (1 if common) |
| list n ≥ 2 | the key is (x, y); `v` x less the x before it; `v` y, less the y before it when x is the same; `v` runs * 2 + (1 if common) |

- At the start of a page the key before is the empty word, or (0, 0). So the first word of a page has 0 same bytes.
- **The keys rise strictly**, inside a page and from page to page. Words are in the order of their bytes. Pairs are in the order
  of x, then y.
- A word is 1 to 1,023 bytes of UTF-8, as the tokenizer gives it (small letters).
- **List 1 is exact:** it has every word of every row, with every row that has it.
- The common keys of a list have the numbers 0, 1, 2, .. in the order of the list, over all its pages.
- x and y are numbers of common keys of list n-1. A key of list n is n common words that follow each other: x = the first
  n-1, y = the last n-1.
- Words follow each other when they are in one text (one input or one output) and their positions are p, p+1, ... Two words can
  have one position (a word after the letters `\n`). Then each choice of one word for each position is a key.
- **A list n ≥ 2 that is in the file has EVERY key of its kind.** A reader reads "the key is not there" as "no row has it".
- Which keys are common is free. The trial: a key in at least 1 of 5 frames.
- The number of lists is free, 0 to 15. The trial: up to list 8. It stops before the first list that has more keys than list 2
  (REPORT-0B, section 3.4).

### 3.8 The rows of a key

A page of rows is three streams, one after the other. Each has the keys of the page in their order.

1. **RUNS:** for each run that has the key, `v` runs left out since the last one (the first: since run 0).
2. **ENDS:** for each of these runs one `v`.
3. **OTHERS:** more `v` for some runs, as ENDS says.

Count only the n rows of the run that CAN have the key. For a word: every row. For (x, y): the rows that have x and have y.
m of the n rows are before the main tree.

- ENDS = 0: all n rows have the key.
- Else ENDS = e * 2 + o. When e > 0, the rows from m + e - 1 to n - 1 have it.
- o = 1: OTHERS has `v` intervals less 1. Then for each interval `v` (rows left out since the last interval) * 2 + (1 if it is
  longer than one row). For a longer one also `v` its rows less 2.
- **In a list n ≥ 2 only a common key has ENDS and OTHERS.** Every other key has RUNS alone. A row of such a run that has x and
  y MAY have the key: its text must be looked at.
- RUNS of a key names exactly the runs that have it.
- A row can be told in both ways. That is right.

### 3.9 Popular blocks

`v` number of blocks. For each: `v` bytes, the text, `v` runs, `v` length of RUNS, `v` length of ENDS, `v` length of OTHERS, then
the three streams, as for a word.

- **What it says:** in each named row the input has this text at its start or right after a plain sign.
- The text is UTF-8 and ends with a plain sign. A reader refuses another end.
- A question that finds its words inside the block has all its rows for sure.
- A row that has the text and is not named costs time only. Which texts are blocks is free.

### 3.10 Limits

A reader tests each limit before it reserves memory. **A writer tests every one too:** a file that no reader takes must never be
made. A block over a limit is left out. Every other case fails the pack, and its traces stay live.

| limit | value | tested by a reader |
|---|---|---|
| footer | 4 KiB | first |
| rows of a pack | 524,288 | footer |
| plain bytes of a frame | 4 MiB | open |
| runs of a frame | 4,096 | open |
| rows of a run | 8,192 | open |
| start text | 4 MiB | open |
| directory, each part of tables, popular blocks: plain bytes | 8 MiB each | open |
| plain bytes of a page of names or of rows | 4 * 524,288 + 64 KiB | open |
| lists of longer keys | 15 | open |
| popular blocks | 256 | open |
| bytes of a word | 1,023 | page |
| packed bytes for n plain bytes | the zstd bound: n + n / 256 + (n < 128 KiB: (128 KiB - n) / 2,048) | open |

**Why 1,023.** The tokenizer leaves out a word of 256 bytes or more BEFORE it makes the letters small, and three letters
(U+0130, U+023A, U+023E) grow from 2 to 3 bytes. The longest word of today has 382 bytes (`gate0 unit`). The limit has room for a later Unicode.

### 3.11 Who finds which fault

| fault | found |
|---|---|
| tail, footer, order and flags of parts, unknown number, wrong pack id or generation | open |
| start text, directory, tables, blocks: checksum, limits, sums, order of first keys | open |
| a frame: checksum, length, one zstd frame, mask, heads, cuts, UTF-8, main tree | when the frame is read |
| a page: checksum, length, order of keys, its first key, the key of the next page, number of common keys, UTF-8 | when the page is read |
| streams of a page too short or too long; a run or row that is not there | when all keys of the page are asked for, else only up to the last key that is asked for |
| **a list, a mark "common", a block, a mask or a time that is right in form and wrong in fact** | **never by a reader. Only the check before a publish (5.3)** |

### 3.12 Schema, tokenizer, format: which number says what

- **format:** what the bytes mean. A reader takes 1 and refuses every other number.
- **tokenizer:** which rules made the words, their positions and the mask. It is the number that decides if the LISTS may be used.
- **schema:** which store build wrote the file. No byte of a pack depends on it. It is there for people and for the rule below.

**The rule for the schema number.** A reader has a list of numbers. It takes a pack when the number is in the list.

- The list starts at the first schema with packs and ends at the schema of the build. A higher number is refused.
- A unit test fails when the last number of the list is not `SCHEMA_VERSION`. So each step of the store must decide: does this
  step change what a pack means? Mostly not: add the number. If yes: the format or the tokenizer number grows too.
- Why it is safe: the store refuses a folder of another schema before it opens a pack (`door.rs`). And what could make a pack
  wrong has its own number.

**The rule for the tokenizer number.** It stands in `tokenizer.rs` and grows with every change of a word or a position.

- The rules also depend on tables in the Rust toolchain: `char::is_alphanumeric` and `char::to_lowercase`. A test holds a hash
  of both answers for every `char`. A new toolchain that changes one fails the test.
- Parts 1 to 3 do not depend on the tokenizer: a plain sign is ASCII. So texts can always be read.
- **Product rule for an old number:** read the texts, use no list, no block and no mask, and make the pack again in the
  background. The trial refuses such a file whole. Test: gate 8.

### 3.13 What can come later with no new format

| need | how |
|---|---|
| another list, previews, a note of the writer | a new kind with SKIP |
| a part that an old reader must not pass over | a new kind without SKIP |
| another compression of a part | a new flag bit: old readers refuse it |
| a start text shared by packs | another number in "start text place" |
| larger frames | a larger limit in a later reader. Old files stay right |

### 3.14 A pack that is made again

After a purge, or when many rows are dead, the same pack id gets a new file with a higher generation.

- **Every row keeps its number.** So no document is written again.
- A dead row (no document names it) is empty: d = 1, cut = all bytes of the input of the row before as the new file has it, rest 0,
  output 0. A dead first row of a run is `0, 0, 0`.
- With d = 1 a dead row starts no tree, so the main tree stays right.
- A live row that shared text with a dead row gets that text itself.
- The start text, the lists, the blocks, the masks and the times come from live rows only.

### 3.15 An example, byte for byte

One run of three rows: (`red fox. big`, `yes`, 1000), (`red fox. old`, empty, 1010), (`red fox. big`, `no`, 1020). Start text
`red fox. `. No longer lists. `python3 writer.py example <file>` writes it (539 bytes) and prints these plain blocks:

```
frame       00 0b 0f | 00 0c 03 | 01 03 03 00 | 02 00 00 02 | "red fox. big" "old" "" | "yes" "" "no"
            mask, 11 bytes of heads, 15 bytes of rests; row 1: d 1, cut 3, rest 3, output 0; row 2 = the input of row 0
names       00 03 big 03 | 00 03 fox 03 | 00 02 no 03 | 00 03 old 03 | 00 03 red 03 | 00 03 yes 03
rows RUNS   00 00 00 00 00 00
rows ENDS   07 00 06 01 00 01         big: 7 = e 3, o 1: row 2 to the end, and OTHERS. fox: all. no: 6 = e 3: row 2
rows OTHERS 00 00 | 00 02 | 00 00     big: one interval, row 0. old: one interval, 1 row left out: row 1. yes: row 0
table 1     01 | 00 03 big | 00 | 2c 23 | 1b 12 | 06 06 | crc crc
directory   28 22 01 d0 0f 14 crc | 03 00      40 packed, 34 plain, 1 run, zigzag(1000), 20 ms; 3 rows, main tree at 0
```

`KEY_PAGES` is `00 01`: no lists, kind 1. The packed sizes (`2c`, `1b`, `28`) depend on the version of zstd.

## 4. The document of a packed span

- Two new number columns (fast, not stored, not searched): `pk_pack` = the pack id, `pk_row` = the row in the pack.
- A document has both or none. With none it is live. With both it has none of these: `input`, `output`, the word fields, the
  stored previews (`pv_*`), and every field of pieces (own numbers, gaps, recipes, ends, stitches).
- Everything else stays, also `has_input` and `has_output`. They say "has text" for a packed span too.
- A span with no text gets a row too. It costs a few bytes, and then "has no `pk_row`" means "not packed" with no other case.
- The pack id is a small counter in the commit payload of the span index (`next_pack`). It is never used again.
- **The payload names each pack:** id, generation, file name, length, `crc` of its footer. Every later commit carries the list on.
- **File name:** `packs/<id>-<generation>-<16 random hex digits>.pack`. A name is never used twice: memory maps are kept by name.

**Two columns cost** 2.1 to 2.4 bytes a row when the store sorts its rows by trace, and nearly nothing when the rows stand in the
order of the pack (REPORT-0B, section 6).

**A trap.** `COPIED_NUMBERS` (`store.rs:4457`) names each number field that is not stored. The test
`a_rebuild_copies_every_field_that_is_not_stored` fails until `pk_pack` and `pk_row` are there. Put them in, do not mute it.

## 5. Making a pack

### 5.1 Which traces

A trace is a candidate when all of these are true:

- each of its spans started before `now - pack_after`;
- it has a document with no `pk_row`;
- this process saw no write to it for one hour, and none waits for a commit;
- it is under the limits: 65,536 rows, 16 MiB of new text, 1 GiB of whole text, no row over 4 MiB less 36 bytes.

The oldest come first. A trace over a limit stays live, and the status says how many there are.

**All live documents of the trace go together**, also two copies of one span id. Each document gets its own row.

**A replaced or a late span makes its trace a candidate again**, by the same rule. Its live spans go into a later pack, as runs
of their own. The old rows stay in the old pack, dead or alive. What this gives back of 79.25x is not measured.

**Size:** a pack is closed at 64 MiB of new text. None is made below 16 MiB, so a small store stays live. Proposal.

**A trace that never ends** (one id for a year, with writes each day) is never a candidate. That is a limit of version 1.

### 5.2 The job

One low-priority thread for the process, one pack at a time. It never holds the writer.

1. It takes one snapshot at commit N, and gives the writer the numbers of its candidate traces.
2. It reads each document in the order of the index: the WHOLE text through `owners::Texts` (section 6), the stored fields and
   the columns.
3. It writes the pack file.
4. From the same documents, in the order of the rows, it writes one new segment of the span index: the FACTS. This is
   `copy_document` (`store.rs:4489`) with no text, no field of pieces and no preview, and with `pk_pack` and `pk_row`.
5. It checks the pack (5.3).

**Why the job makes the segment.** The reference comes from the document that gave the row, and nothing is looked up by id. And
the writer has little to do at the swap. The segment writer of a big load works in this way today (`bulk.rs:296`, `:568`).

**The touched rule.** From step 1 on, the writer knows the numbers. An append, an `upsert`, a delete, a drop, a rebuild or a purge
that touches one of them cancels the whole job. Its files are thrown away. The touched trace is no candidate for one hour.

**Files.** Write `packs/` with our own file handle, never through `index.directory()`. That one is Tantivy's managed folder: it
would list the file as its own and remove it as unused. Flush the file, then the folder `packs/`, then the store folder the
first time.

**Memory of the job.** The trial used 1,148 to 1,318 MB for one pack. That is too much for the product. Proposal: several passes.

- Pass 1 reads the texts, at most 9 at a time (a row compares with the 8 rows before it), and writes the runs to a temporary file.
- Pass 2 takes the start text and packs the frames, one at a time.
- Pass 3 makes list 1 and each longer list from the frames, with sorted parts on the disk.
- The job stops reading a trace as soon as it is over a limit, so it holds at most 16 MiB of pieces of one trace.
- Bound to prove: 512 MiB, counted by an allocator. OPEN. If it does not hold, packs get smaller, and then the size decides.

### 5.3 The check before a publish (R8)

A reader cannot see a list that is right in form and wrong in fact (3.11). A review proved it: all rows were equal, and the file was
bad. So the job opens the closed file again, as any reader does, and compares it with the texts of the snapshot:

1. every byte against the checksum of its part;
2. every row: input and output are equal to the source;
3. list 1 and every list n ≥ 2: the same (key, row) pairs as the texts give, both ways. For a key that is not common: the same runs;
4. each row of a popular block has the text;
5. the times of each frame enclose its rows; the mask of each frame has every bit it needs;
6. each document of the new segment has the facts of its source, and `pk_row` names its own row.

**A form for step 3 with little memory (proposal).** For each (list, key, row) take a 128-bit hash and add them all up. Do it once
from the lists and once from the texts. The two sums must be equal. The order does not matter, so nothing is sorted.

A difference: no publish, the files go away, the traces stay live, the status shows the error. **The time of the check is not
measured** (gate 2). It may cost as much as making the pack. That is accepted: it runs in the background.

### 5.4 The publish: one pack, one commit (R7)

**Decision: one pack file is published in ONE commit, and so is each of its traces.** Revision 2 also said "at most 8,000 spans a
commit". That rule is gone. It was there because the writer added each document. Now it adds one ready segment.

**Why it must be one commit.** A pointer (section 6) names a piece of another span of the trace. If the owner goes in one commit and
the pointer in the next one, a crash between them leaves a span with no text. A trace can have 65,536 rows.

The writer does this, on its own thread, as a drop does (`drop_old`, `store.rs`):

1. Commit what waits. So the swap commit holds the swap and nothing else.
2. Is a candidate touched since N? Then stop: the job is cancelled.
3. `bulk.settle`: no group waits.
4. One delete: "the trace number is one of these AND the document has no `pk_row`".
5. `IndexWriter::add_segment` with the segment of the job.
6. Commit the span index ONLY, at the same write-log number, with the pack in the payload.
7. `FactCache::forget_nums` for all candidate traces (section 6, step 5). `next_piece`, `text_bytes` and `spans` do not change: this is
   not a write.

The traces index does not change, for no summary changes. Readers and the S3 uploader know this case: a merge also changes one
`meta.json` at the same log number.

**A trap in steps 1 and 4.** Tantivy can give a segment from `add_segment` also deletes that were pushed BEFORE the call
(`bulk.rs`, module text; `DeleteQueue::cursor`). A load has the wrapper `Before` against it, but a store with no load has not
(`bulk.rs:618`).

- The delete of step 4 cannot hit the new documents: they have a `pk_row`.
- An older delete could: "remove span X", from an `upsert`, would remove the packed new copy of X. The commit of step 1 makes every
  segment read all older deletes, so the queue is empty at step 5. That is a detail of Tantivy, so a test must hold it.
- Proposal: also give the segment a number in `born`, and wrap every delete from then on.
- **Test:** upsert X, commit, pack its trace, publish: X is there, once, with its new text. Also with no other segment change
  between the two commits.

### 5.5 A crash

| stop | at the next open |
|---|---|
| while the job runs | no payload names the files. The open removes them |
| after the files are flushed, before the commit | the same |
| in the commit | Tantivy has the old or the new `meta.json`. Never a part |
| after the commit | all is published. The old segments go at the next clean-up |

- `remove_unfinished` (`store.rs:4598`) looks only for segment names today. `packs/` needs its own clean-up: every file that the
  payload does not name goes, also temporary ones. Only the writer does this, at the open.
- **Not in the write log.** A pack changes no answer. A store that is made again from a copy of the log has fewer packs, and it
  makes them again.

### 5.6 When does the old text leave the disk?

Only when the segments that held it are written again. The merge rule does that when more than 30% of a segment is dead
(`merge.rs:47`). A segment with no live document goes at the commit.

- Packs take the oldest traces first, so most old segments die whole. **Not measured:** how much text stays in segments that are
  under 30% dead. Gate 5 measures it on both agent sets.
- The new segment covers old times, next to old segments that cover the same times. The merge rule joins neighbours in time
  only. **Measure:** how many segments cover one moment after 20 packs.
- Its documents are small (facts only). The merge cap uses the mean size of the last written spans. Measure if such segments join.
- **Built at gate 10 (D-pack-fs-8):** right after a swap the writer rewrites, alone, each segment that the swap left more than
  30% dead (`CappedMerges::dead_alone`, `merge.rs`). So the old text also leaves a store with no more writes. Test: `tests/pack_dead_text.rs`.
- **After a stop, a full disk or a merge at the swap (D-pack-fs-12):** the writer looks again (`Writer::dead_text_look`): once after the
  open of a store with packs, and each minute while a segment waits. Test: `tests/pack_rewrite.rs`.

## 6. Pieces: what happens to owners and pointers

Pieces ("store once") will be ON by default. So nearly every live trace that a job reads has them. This section comes from the code
of the engine and `crates/core/docs/agent-pieces.md`. Each step names its test.

### 6.1 The facts

- A long text is cut into pieces. A span OWNS a piece when its document holds the text. A later span of the same trace and the
  same hour that has the piece holds a POINTER: the number of the piece.
- **The unit is one trace and one hour.** No pointer goes to another trace or another hour.
- An owner is found by its number, in a document that is live. No live owner is an error, "no live owner in its trace and hour"
  (`owners.rs:348`), never a shorter text.
- The writer keeps a TABLE for each trace in its cache: which pieces the trace has, and their numbers. A new span is compared with
  this table, and only with it.

### 6.2 Step by step

| # | step | what must happen | test |
|---|---|---|---|
| 1 | Read | The job reads ASSEMBLED texts, through `owners::Texts`, in the mode for one trace (`of_trace`, `owners.rs:187`). It holds each piece until its last text has it. | a store with pieces, and the same store without: the two packs have the same bytes in FRAMES |
| 2 | A piece with no live owner | An error. The trace stays live, the job goes on with the others, the status shows it. Never a shorter row. | make the fault by hand (feature `test-pieces-by-hand`): no pack has the trace |
| 3 | The text leaves | ALL live documents of the trace go in ONE commit. So each pointer goes together with its owner. Nothing is written again for the pieces. | after a swap, for each live document: every pointer has a live owner. A stop at every step of 5.4 |
| 4 | A write between the snapshot and the swap | A new span can point to a piece of a candidate. After the swap that text would be gone. So any touch cancels the job. | write a span with the same prompt after the snapshot: the job is cancelled, all texts are right |
| 5 | The writer's cache at the swap | The table still names pieces whose owner has left. The next span would get a pointer to nothing: lost text. So `forget_nums` drops facts and table of each packed trace, in the same step, before the next write. | swap, then write a span with the old prompt at once: its document owns its text |
| 6 | A late span of a packed trace | No table in the cache, so the writer may load it from the last commit (`load.rs`). The load reads the columns of own pieces and pointers. A packed document has none, so it adds nothing. An hour with no own piece starts with an empty table. So the late span owns all its pieces, with new numbers. | the same as 5, but with a new process between; then a second late span: it points to the first late one, never to a number of before the swap |
| 7 | `upsert` of a packed span | The old version has no own piece, so no other span points to it and there is nothing to prove (`row2`, `store.rs`). The old document is deleted, the new one is live and owns its text. The old row is dead. | replace a packed span with the same text, with another text, with none |
| 8 | An hour is written again (`rebuild`, `store.rs`) | Today it collects EVERY live document of the trace and hour, and deletes them all by a time range. A packed one would come back with an empty text. So both the collect and the delete get the condition "has no `pk_row`". | force it (`testing::DIRTY`) in an hour with packed and live spans: packed documents are the same as before |
| 9 | The publish itself | It must not run as "an owner changed, write the hour again". That path would write all hours again, and by 5.2 a rebuild cancels the job. The swap calls no `apply` and marks no hour. | count the rebuilds over a publish: 0 |
| 10 | Delete a trace, drop by time | Both kinds of documents have trace number and time. The deletes of today find both. Pointers inside the trace go with it. | the model test, with packs |
| 11 | Purge | Two different texts must go: the old live copy, still in a segment as a dead document after the swap, and the dead rows in packs (section 9). | plant a text, pack it, delete it, purge: no file has it, also unpacked |
| 12 | Search | The search of pieces answers for documents with own text or pointers. A packed document has neither, and "no piece" must not mean "empty text". | each kind of text condition inside `not`, on a store with packed and live spans |
| 13 | Previews and summaries | A commit that touches a packed trace can need an old preview again (`stored_texts`, in `commit_inner`). It reads the row from the pack: at most one frame for each preview, on the writer thread. | a late span that changes which span gives the preview |
| 14 | Replay of the log | In a replay no table is loaded, so each text is whole. Records after the swap come on top of it. | stop after the swap with late spans in the log |
| 15 | Pieces off and on again | Packed documents have no field of pieces. Nothing changes for them. | change the option between two opens |

**A new rule for the store check (I4).** A document with `pk_row` has none of the fields of text and pieces. Its pack is in the
payload, its row is in the pack, and no other live document names that row. The check tool and the tests both ask it.

### 6.3 What does not work, said plainly

- **A late span never shares with a packed text.** No pointer may go into a pack: the pack can be made again or go away. So the first
  late span of an hour holds its whole history again. In the trial 1 span in 200 written again takes `swe` from 91.16x to 79.25x.
- **A trace cannot be packed in part inside an hour.** An owner would leave and a pointer stay. So one row over 4 MiB keeps its whole
  trace live. Packing hour by hour is possible by the facts of 6.1, and it is not in version 1.
- **Two owners never merge.** Pieces that two traces share are stored for each trace, in live stores and in runs. Only the start text
  helps in a pack.
- **The cost of step 1 is not measured** on a store with many pointers. The trial read the raw source lines.

## 7. Reading

### 7.1 A snapshot

- A snapshot is the searcher AND the packs that its own `meta.json` names. The pack list must come from the same bytes as the segment
  list. A read-only store pins them already (`Follow`, `Pinned`, `store.rs:4893`).
- **Why the same bytes.** After a purge the same id has a new generation with empty rows. An old searcher with the new file would
  give an empty text for a span that it still shows.
- All packs of a snapshot are OPENED as files before it is shown. Their tables are read at first use. A file that is not there:
  read `meta.json` again, as for a segment file, and then an error.
- The snapshot holds the files. So a pack that goes away stays readable until the last query ends.
- Open them through the folder type of the engine (`IndexDir`, `Pinned`, `S3Dir`), so a map, a bucket and a test folder all work.

### 7.2 Who reads a text

A document with `pk_row` gives its text from its pack. `owners::Texts` gets that one more source. These places make a `Texts` today
(found with grep on main `40b82acd`), and each needs a test on a packed span:

| place | who |
|---|---|
| `query.rs:924`, `:956` | `get_span`, `get_trace` |
| `query.rs:1560`, `:3032` | previews of lists |
| `store.rs:3869` | old previews that a commit needs again (`stored_texts`) |
| `export.rs:312`, `:464`, `:575` | the export and its cursors |
| `why/read.rs:355`, `:606` | `why`, which also reads the text itself (`:413`, `:429`) |
| `store.rs:3419` | the rebuild of an hour: it never sees a packed span (6.2, step 8) |
| `scan.rs:617`, `scan_stream.rs` with `owner_stream::Resolver` | the search in texts of live spans. **A second resolver.** Packed spans must be left out before it (6.2, step 12) |

- `get_trace` of a packed trace opens each frame of its runs once, not once for each span.
- An export in time order can open one frame many times, because the rows of a pack stand in tree order. Keep the last few frames
  under the memory of 8.6. Measure.

### 7.3 Previews of a page

A page of 50 packed spans needs up to 50 frames. Version 1 has no previews in the pack. Gate 4 measures the page. If it is over the
stop rule (gate 0), previews come as a new part with the SKIP flag. The format allows it (3.13).

## 8. Search

### 8.1 Where it goes in

`Store::build` (query.rs) makes a part for each text condition, and today it wraps some with `Scan`. With packs, each text part gets
two answers that add up: the live one for documents with text, the pack one for documents with `pk_row`. Never both for one.

- The words, positions and refusals come from the parser of the engine. The trial compared both on 20,000 texts: no difference
  (`0b-rules.txt`).
- `Words`, `Narrow` and the first exits of `Scan` would leave out words that only a pack has. With a pack in the store they are off
  until each one is proven.

### 8.2 One text condition on one pack

1. The other conditions first: the time range, then user, name, .. from the facts of the documents in it. Through the two
   columns they give the rows INSIDE. A pack with no row inside is left out before a byte of its lists is read.
2. List 1 gives the rows of each word. A word that is not there: no row.
3. Then list 2, 3, .. for words that follow each other, as long as the keys are common. They give two sets: SURE (the row has the
   text) and MAY (only the text can say).
4. `prefix` and `contains`: all words of list 1 that fit, their rows joined.
5. The popular blocks add sure rows.
6. Only rows that are inside, MAY and not SURE open their frame. A frame is unpacked once. Shared text is looked at once for all
   rows that share it.

**Where the lists say nothing for sure:** two words at one position, a key that is not common, a lookup with no memory left. Each only
opens more frames. The answer stays exact.

### 8.3 Counts, lists of spans, lists of traces

- **Count:** sure rows plus the rows that their texts confirm, less the dead ones. Dead = not named by a live document.
- **Newest 50 spans:** packs and frames from new to old by their times. Stop when nothing left can be as new as the worst kept row. The
  slices of `top_by_time` are frames here, not segments. The packs are asked in groups: 8.7.
- **List of traces:** it gives the exact total, so it cannot stop at 50. It costs what a count costs.
- Packed and live matches of one trace join by the trace number of the document. A trace counts once.
- Rows can stand in any order in a segment. The two columns are the only truth.

### 8.4 The work limit

**Decided:** `contains` and `prefix` over several words are allowed, with a limit on the work of one call. No list helps the worst case:
5,561 of 5,607 frames on `swe`.

- **What it counts:** the plain bytes of the pack frames that ONE call must open to look at text. The directory has this number for each
  frame. It counts for all packs together, for every kind of text condition.
- **What it does not count:** reads of lists, live segments (they have their own limits), and calls that read texts by id:
  `get_span`, `get_trace`, the export, previews.
- **When it is known:** for a count and a trace list, after the lists and before the first frame opens. So a refused call costs only the
  lists. For the newest spans it is added up as frames open.
- **What the user gets:** `Error::InvalidQuery` (HTTP 400). Never a part of the answer. The text says the MiB needed, the limit, and
  the ways out: a shorter time range, one more condition, whole words, or the option.

An example, with made-up numbers:

> text: this search must read 5,310 MiB of packed text, over the limit of 2,048 MiB. Use a shorter time range or one more
> condition, search for whole words, or raise `pack_scan_bytes`.

- **The option:** `Options::pack_scan_bytes`, `--pack-scan-bytes`. Start value 2 GiB. `swe` whole is 1,133 MB, so nothing on it is refused.
  **OPEN:** the final value. Rule: the largest value with which no family of the timed run is over 500 ms.
- **A replay lifts it.** A delete by a filter that ran at its first run must run again, or the store does not open. `word_limit` has
  the same rule (`store/delete.rs:416`). A filter delete over the limit at its first run is refused, and the log says so (D322, D699).
- **Two stores with the same spans can differ in a refusal**, when one has packs and one has not. They never differ in an answer.
  The word limit of today has the same property.
- **The word limit of `errorText`** is asked in the order of the engine, and only where a row is left (D-pack-int3-2).
  One case is left where packs refuse and the control answers: `agent-pack-store-search.md`, D-pack-6b-9.

### 8.5 From a row to its document

- On disk only the two columns. Nothing is built at the open.
- The first question that needs documents of a pack builds its entries: unbroken ranges of rows that are unbroken ranges of
  documents, 16 bytes each. They live in the memory of 8.6 and go when room is needed.
- Worst case: one entry for each row, 8 MiB for a full pack. For 100 million rows that is 1.6 GB (calculated), so never all at once.

### 8.6 Memory

One account for all packs of the process, with a limit. Reserve first, then use. Proposal: 128 MiB, OPEN until gate 7.

- In it: start texts, directories, tables, blocks, entries, live rows, unpacked frames, sets of rows.
- An open pack of `swe` holds about 70 KB, and up to 16 MiB with 256 blocks and 524,288 rows. Its start text, up to 4 MiB, is apart:
  it comes with the first frame. When room is needed the start texts go first, then the packs, the least used one first.
- **No deadlock:** never wait for memory while holding the writer, the turn of the scan or another reservation. A call that gets no
  room works on one pack and one frame at a time. That always fits.
- A set of rows that has no room is not kept: its key counts as "not common". More frames open, the answer is right.
- Open files: a limit for the process. 100 stores of 200 packs would be 20,000 files.

### 8.7 The order of the search (revision 4)

Gate 0 said where the time goes (0.1). The answers were right, so the rules of 8.1 to 8.6 stay. Two changes of the
ORDER, and nothing else:

**(a) Several packs are asked at once.** For a list: while nothing is found. A count asks every pack.

- **A count and a list of traces** ask every pack that has a row inside, in TWO ROUNDS (gate 7). Round 1: the
  lists of every pack. Then the work of 8.4 is known, and a call over the limit is refused. Round 2: the frames.
- In each round the packs go to a bounded number of threads. Each thread takes the next pack.
- Between the rounds a call keeps the sets of a pack while it has room for them. Else round 2 asks the lists again.
- **The newest 50 spans** take the packs from new to old, in groups. A group is asked at once. The next group is
  asked only while a pack that is left can be as new as the worst kept row.
- **The groups, exactly (gate 7).** Packs are sorted by the newest start of their live rows, then by their id.
  The groups have 4, 8, 16, 32, 32, .. packs.
- **The worst kept row inside a group** is the one of the moment when the group began, for every pack of it.
- **The same answer in every order.** A count is a sum. A list joins its rows by time and ids. Nothing depends on
  which thread ends first.
- **The groups come from the times of the packs**, never from the threads. So the frames that a call opens are the
  same in every run, and the work limit (8.4) refuses the same calls.
- **Bounded.** The threads have a limit for the process: one for each call, and 8 helpers for all calls. A call
  that gets no memory works on one pack and one frame at a time (8.6). An error of one pack is the error of the call.
- **Little memory opens the same frames (gate 7).** The room for the sets of a question is a fixed number for a
  pack, reserved first. One pack at a time is slower. It is never another answer or another refusal.

**(b) The live rows are asked at the same time as the packs.**

- A text condition has two answers that add up (8.1): the live one and the pack one. Revision 3 asked the live one
  first. Now both run together.
- Each answer is exact for its own documents. No document is in both. So the sum is the same.
- **The live part never gives its rows to the pack part (gate 7).** For a list of spans each side makes its own
  list and stops by its own rows. Else the frames that open would depend on which side is faster.
- The pack part must never wait for the scan of the live part while it holds a reservation (8.6, "no deadlock").

**What is proven where.** Change (a) for counts: gate 6. Change (a) for lists, and change (b): gate 7. The times
of both: gate 10, by a new timed run. **No time of 8.7 is measured.**

## 9. Delete, replace, drop, purge

**A row is dead when no live document names it.** Nobody writes that down. It follows from the documents.

- **Live rows of a pack** are counted from the columns. The count of one segment is kept by (segment id, its delete number).
- **Delete a trace, or by a filter:** the documents go. Packed text is hidden at once. The filter must find the same traces with
  packs and without (section 0, rule 4).
- **Drop by time:** the documents go. A pack with no live row leaves the payload at that commit, and its file goes after it.
- **More than a third of the rows dead:** the pack is made again (3.14), one commit with a new payload and no change of a document. Empty
  rows of an earlier purge do not count as dead, or it never ends.
- **A file goes only after the commit that does not name it.** On a stop between, the next open removes it.

**`purge_deleted` promises that no file has a deleted text** (`store/delete.rs`). With packs:

1. It cancels the pack job and removes its files. A pack made before a purge is never published after it.
2. The merges of today run: no segment has a dead document. This also removes the live copies that a swap left behind.
3. Every pack with a dead row is made again from its live rows. The call waits for it.
4. One commit names the new generations. The old files go, and the readers of this store move to the new snapshot
   (`purge_end`, `store/delete.rs:700`).

- A delete that comes during the purge makes new dead rows. They belong to the next purge, as today.
- `PurgeReport` gets: packs made again, rows emptied, bytes before and after.
- The trial made this file: `gate0 purge`, in half of the made-up stores. Results: `REPORT-0C.md`.

## 10. Copies of a store

| place | today | what to do | test |
|---|---|---|---|
| `CommitPoint::files` (`store.rs:4781`) | files of both `meta.json` | also each pack of the payload | a backup during publishes and purges opens, all texts right |
| Backup (`backup.rs:292`) | opens all files, then copies; reads `meta.json` again when one is gone | the same, with packs | a purge between the read and the open |
| `disk_bytes` (`store.rs:6781`) | two folders | also `packs/` | the sum of the files |
| S3, names (`s3/src/lib.rs:367`) | takes only `[traces/]<32 hex>.<ending>` | also `packs/` with the exact form of 4, nothing else (a name is a path in a download) | `packs/../x` and like names are refused |
| S3, upload and download (`s3/src/sync.rs:403`, `:463`) | two folders | a third one | MinIO: upload, kill, restore |
| S3, reader (`s3/src/reader.rs:492`) | ranges through a block cache | open a pack with one read of its end; frames by range | count the reads of one question |
| S3, clean-up in the bucket | by manifest | packs like segment files, with the same wait | a reader with an old manifest still reads |

**Upgrade in place** (`store/upgrade.rs`) builds a new folder from every span. With packs it must not unpack them:

- It CARRIES a pack: a hard link in `gen-N+1/packs/`, a copy when links do not work. The facts of packed spans go over with their two
  numbers, and no text is read.
- The new schema number goes into the list of 3.12. A step that changes the tokenizer: texts are read, the pack is made again later.
- A pack format that the new build does not know: its rows are written as live spans, then packed again.
- Undo and the purge of the old copy work, for each folder has its own link. A purge in the new folder makes a new file there, and it
  removes the old folder first, as today.

## 11. Settings and status

- Built at gate 10 (D-pack-fs-7), in every build.
- `Options::pack_after: Option<Duration>`, `--pack-after 7d`. Default: off. Off again: no new pack, old ones stay readable.
- In the packages: `packAfterMs` (Node), `pack_after_ms` (Python).
- `Options::pack_scan_bytes` (8.4).
- Status (`Store::pack_status()`, and `packs` in `GET /v1/storage` of the server): packs, their bytes, rows live, dead and emptied, traces over a limit, jobs done, cancelled and failed, the last error, the
  time of the last pack.
- A job needs free disk: its pack, its temporary file and its segment. It asks `min_free_bytes` first, and does not start without room.

## 12. Limits of version 1, and what is OPEN

**Limits.** No merging of small packs. No unpacking. No start text for many packs. No packing by hour. No sharing between runs. A trace
over a limit stays live. The list of packs is in every commit: about 120 bytes for each pack (calculated), so 1,000 packs are 120 KB.

| OPEN | who decides |
|---|---|
| the times with the two changes of 8.7; a page with previews | gates 4, 6, 7, and the timed run of gate 10 |
| memory and time of the job and of its check | gates 2 and 3 |
| space during and after a publish | gate 5 |
| segments that cover one moment, after many packs | gate 5 |
| the value of the work limit and of the memory for packs | gate 7 |
| many packs: the trial had 17 at most | gate 7, with 200 |
| what packing replaced spans again gives back | gate 9 |
| `text` in attributes and events of real senders | not in the data sets. Nobody measured it |

## 13. The gates of the product build

**`main` can ship after each gate.** Until gate 10 the two columns and the payload field existed only in the test format
(the feature `test-next-format`), as schema steps do. Gate 10 alone made the real format step: since it the normal build
is format 15 and has the packs, and the test format is 16. The option is off by default.

Each gate is work for one builder, with one review by somebody else. A gate that fails its stop rule stops the work after it.
"The control" = the same writes into a store with no packs.

| gate | delivers | test | stop rule |
|---|---|---|---|
| **0. Times** | the timed run of the trial, on a quiet machine. **Run: section 0.1** | the timed run of the trial (run by the main session): 936 questions, 3 kinds, live store next to it | the rule below the table (revision 4). Then the design changes first |
| **1. Reader** | `crates/core/src/pack/`: footer, tables, frames, lists of one file. No store uses it | every file of `writer.py cases` in `testdata/packs/` (73 files, 1.2 MB); 3,000 changed bits; cuts; an allocator that counts | one file that must be refused opens; a panic; more memory than the limits say |
| **2. Writer and check** | texts -> file, with bounded memory; the check of 5.3; a tool `check` | the made-up texts of `synth.rs` (of the trial, not in the repo any more); the planted bugs of the writer; the bytes of the trial for the same input and the same choices | over 512 MiB and no smaller pack holds 88x; a planted bug that the check does not see |
| **3. Reading documents** | the two columns and the payload in the test format; `Texts` with packs; snapshots; a test-only publish into a store with no traffic | each reader of 7.2 against the control; rule I4; a lost and a damaged file | one empty or wrong text |
| **4. Pages** | `get_trace` and lists of packed spans, frames kept between rows | counts of frames for a trace, a page of 50, an export | a page over the rule of gate 0: then previews as a new part first |
| **5. Job and publish** | candidates, job on a thread, touched rule, the swap of 5.4, clean-up at the open, status | the table of 6.2, one test for each step; stops at each step of 5.4; the test of the old delete; the model test with packs | one lost text; p99 of writes during a publish over 1.2 times without; live text left after the merges over 10% of what was packed (the 10% is a proposal) |
| **6. Search: counts** | 8.1 to 8.3 for counts and filters, `not`, `or`, two texts; change (a) of 8.7 for counts. **6a:** the search inside packs, a library with no store (`agent-pack-search.md`). **6b:** the store part | 6a: random questions against a scan of the texts, the same count in every order of the packs. 6b: the shared query examples; random filters, packed and live and dead rows mixed, against the control | one wrong count; a count that depends on the order of the packs |
| **7. Search: lists, limits** | newest spans, trace lists, pages; the work limit; the memory of 8.6; change (a) of 8.7 for lists and change (b) | the same questions, all pages, the same page in every order of the packs; 200 packs with room for 5; a filter delete over the limit, live and at a replay; a count of the frames that a call opens, the same in every run | one wrong page; memory over the limit; a call that never ends; a refusal that depends on the threads |
| **8. Purge and again** | packs made again, purge, drop of whole packs; a pack with an old tokenizer number | plant a text, delete, purge: unpack every part of every file; a purge that races with a job and with a delete | the planted text in any file |
| **9. Copies** | backup, `disk_bytes`, S3, upgrade, undo | the table of section 10, with MinIO; an upgrade that is stopped at each step | a copy that does not open, or has another text |
| **10. Format step, measure** | the real schema step (one step, together with the other changes that wait for one), the options, the pages for users. **Built:** D-pack-fs-1 to D-pack-fs-11 (`docs/PLAN.md`), F231. The timed run is OPEN (D-pack-fs-11) | quiet machine, all data sets, against `main` with packs off and on | packs off: any change of size or time; packs on: the rules of gate 0, by a new timed run with the two changes of 8.7 |

**The stop rule of gate 0 (revision 4).** The three kinds are: the newest 50 spans, a count, a list of traces. The
design stops when one of these is true:

- a median over 50 ms for any of the three kinds;
- a worst over 250 ms for the newest 50, or over 500 ms for a count or a list of traces;
- a family over the old median limit (10 ms for the newest 50, 20 ms for a count and a list of traces) that is
  slower than the live store by more than 10 ms;
- under 88x with 64 MiB packs on an all-old set.

**Why it changed.** The old rule had a median limit alone. Gate 0 had cells over it that were faster than the live
store (0.1). The owner's rule asks for 100 ms, or 1.2 times the time without the feature.

**OPEN since the review of gate 6a (its finding 12). The owner decides:**

- The rule above says "a family over the old median limit". The table of 0.1 counts cells. Which one is meant?
- The new limits (50 ms, 10 ms) were chosen after the run of gate 0, next to its results (49 ms, 6 to 10 ms).
- Gate 4 says "a page over the rule of gate 0". A page with previews is none of the three kinds. Which number holds?

**Order.** 1 and 2 can run side by side: the files of the second writer are the meeting point. 3 needs 1. 5 needs 2 and 3. 6a needs 1 and 2. 6b needs 3 and 6a. 4, 7 and 8 come
after them. 9 needs 5 and 8. Turning the option on by default is a decision of its own, after gate 10.

**A limit needs an honest file.** A file that only claims a wrong size proves nothing: another test refuses it too, and nobody sees that
the limit is not tested. The trial had this fault (REPORT-0C, section 5).

`writer.py cases` makes a pair for each limit of 3.10, with right numbers: once at the limit and once over it. The pairs for a page and
for a table are only near the limit.

**For the tests of every gate:** the made-up stores of the trial (`synth.rs`, not in the repo any more) have the hard cases: replaced spans, two copies of one id,
words after `\n`, long words, runs that are cut, traces over a limit, dead rows, a purge. Copy the cases, not the code.
