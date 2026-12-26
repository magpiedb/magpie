# A `contains` search over HTTP/2: the rows share their searches for the first match

What: over HTTP/2 each row of a searched trace list asked alone for its first match (`../first-hit`). For a `contains` text (`*piece*`) each of these searches walks the whole word list. Now 8 or more rows share them over HTTP/2 too. Words, phrases and prefixes still ask alone there.

Old: main at 1dcd7f43. New: this change. Both are real builds of `magpie-server` with their own viewer.

Machine: a cloud VM, 4 cores, Linux, Node 24.24.0, headless Chromium, shared with other work. Old and new took turns, in the other order each time. The load before and after is in each row of the raw files.

```sh
export NODE_PATH=<the folder of Playwright>
node compare.mjs <old magpie-server> <new magpie-server> run.json                 # about 13 minutes
node compare.mjs <old> <new> run2.json --only=ids160k-10,loops-ids,ids160k        # about 11 minutes
node compare.mjs <old> <new> prefix.json --only=ids160k,loops,worst '--q=chargeb*'
node compare.mjs <old> <new> mixed.json --only=ids160k-10,loops,worst --rtt=20 --runs=1 '--q=dispute *hargeb*'   # under a minute
```

It exits 1 when a row shows another text in old and new, or when the page did not come over HTTP/2.

## Results: `*hargeback*`, 50 rows

Medians of 5, ms from the Enter key. CPU: of the server, for the whole search with its list.

| Store | Round trip | Searches | First 9 rows | All 50 rows | Server CPU |
|---|---|---|---|---|---|
| 160k spans, 40 ids each (`run2.json`) | 20 ms | 50 to 2 | 22,095 to 3,630 | 22,259 to 3,767 | 79,800 to 8,270 |
| | 100 ms | 50 to 2 | 22,229 to 4,062 | 22,561 to 4,192 | 78,440 to 7,380 |
| 160k spans, 10 ids each (`run2.json`) | 20 ms | 50 to 2 | 1,531 to 550 | 1,581 to 570 | 4,800 to 1,110 |
| | 100 ms | 50 to 2 | 1,986 to 849 | 2,019 to 883 | 5,510 to 1,340 |
| loops of 40 turns, with ids (`run2.json`) | 20 ms | 50 to 13 | 649 to 268 | 695 to 475 | 1,840 to 790 |
| | 100 ms | 50 to 13 | 1,018 to 728 | 1,118 to 1,071 | 2,000 to 830 |
| loops of 40 turns, few words (`run.json`) | 20 ms | 50 to 13 | 327 to 253 | 363 to 326 | 350 to 180 |
| | 100 ms | 50 to 13 | 660 to 690 | **691 to 921** | 340 to 180 |
| worst: loops of 99 turns, few words (`run.json`) | 20 ms | 50 to 25 | 321 to 223 | **353 to 406** | 350 to 240 |
| | 100 ms | 50 to 25 | 659 to 695 | **687 to 1,262** | 330 to 260 |

`run.json` also has the first and third store, on a busier machine: the first was slower on both sides (100 ms, all rows: 46,362 to 7,402), the third about the same (all rows within 6%).

## What gets slower

- Loops with few different words. The walk of a short word list costs little, and a shared answer has up to 400 hits.
- The worst store, at 100 ms: the last row comes 575 ms later (1.8 times the time), and the answers have 644 kB, not 15 kB. The first 9 rows come 36 ms later.
- Loops of 40 turns, at 100 ms: the last row comes 230 ms later, the first 9 rows 30 ms later.
- Why the last row waits: at most 4 shared searches run at once (`web/viewer/src/lib/share.ts`).

## No change for a prefix, the same text

- `chargeb*` (`prefix.json`, 3 stores): 50 searches in old and new. All rows: 273 to 278 and 561 to 571 ms, 259 to 256 and 611 to 612, 270 to 270 and 621 to 622.
- Every row had the same HTML in old and new in all four files. `mixed.json` is a word with a `contains`; it shares.

## A store of 480k spans (not measured here)

`skeptic-480k.json`: copied from an earlier review. It ran a prototype of this rule, its viewer served by the proxy. The store is gone, and the time range of "older runs" was not recorded.

| List | Round trip | Runs | All 50 rows | Server CPU |
|---|---|---|---|---|
| older runs | 20 ms | 1 | 17,320 to 4,200 | 65,600 to 13,440 |
| older runs | 100 ms | 1 | 16,910 to 3,988 | 63,160 to 12,350 |
| newest runs | 20 ms | 3 | 2,310 to 1,543 | 8,250 to 6,260 |
| newest runs | 100 ms | 3 | 2,279 to 1,761 | 5,630 to 4,120 |

The rows of the older runs are single runs: read them as a size, not as a number to quote.

## Limits

- Made-up runs, one local store, Chromium only. The network is a model in a proxy (`../first-hit/proxy.mjs`).
- 40 ids in every span is an extreme store. The store with 10 is closer to normal, but no real store was measured.
- Not measured: S3, HTTP/3, a store larger than memory, several users at once.
