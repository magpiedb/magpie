| idea | small | % | real-wildchat | % | real-swe-smith | % | small: gap to Quickwit at file lengths | small: gap at du (estimate) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| parent_span_id: drop its terms (kept stored) | 2,689,450 | 0.52% | 2,936,278 | 0.51% | 532,891 | 0.16% | 34,619,889 | 64,509,526 |
| tr_root_span_id: drop its terms (column kept) | 1,931,124 | 0.38% | 2,576,642 | 0.45% | 133,295 | 0.04% | 35,378,215 | 65,267,852 |
| tr_id: drop the duplicate (summaries found by trace_id and doc_type) | 3,433,855 | 0.67% | 4,564,429 | 0.79% | 232,250 | 0.07% | 33,875,484 | 63,765,121 |
| span_id: a term of a 64-bit hash of (trace id, span id) in place of its terms | 1,259,654 | 0.24% | 174,253 | 0.03% | 281,047 | 0.08% | 36,049,685 | 65,939,322 |
| trace_id: a term of a 64-bit hash in place of its terms (span index) | 1,503,299 | 0.29% | 1,841,630 | 0.32% | 113,521 | 0.03% | 35,806,040 | 65,695,677 |
| span_id: no terms (the trace's term, then its span_id column) | 16,892,270 | 3.28% | 9,708,095 | 1.68% | 7,264,645 | 2.15% | 20,417,069 | 50,306,706 |
| Experiment B, H1: W shared per trace and hour, exact membership | 12,780,464 | 2.48% | 2,232,153 | 0.39% | 5,565,944 | 1.64% | 24,528,875 | 54,418,512 |
| Experiment B, H2: W as the words of each pointed piece (membership by r_piece) | 14,839,824 | 2.88% | 279,411 | 0.05% | -5,330,683 | -1.57% | 22,469,515 | 52,359,152 |
| no W at all (found at query time from positions, o_in and r_piece) | 35,104,850 | 6.82% | 18,933,750 | 3.27% | 18,066,544 | 5.33% | 2,204,489 | 32,094,126 |

| sum of disjoint fields (arithmetic, not one measured store) | small | real-wildchat | real-swe-smith | small: gap at file lengths | small: gap at du (estimate) |
|---|---:|---:|---:|---:|---:|
| the three lossless drops with no read change | 8,054,429 (1.57%) | 10,077,349 (1.74%) | 898,436 (0.27%) | 29,254,910 | 59,144,547 |
| + span_id pair hash | 9,314,083 (1.81%) | 10,251,602 (1.77%) | 1,179,483 (0.35%) | 27,995,256 | 57,884,893 |
| + span_id no terms | 24,946,699 (4.85%) | 19,785,444 (3.42%) | 8,163,081 (2.41%) | 12,362,640 | 42,252,277 |
| + span_id no terms + no W | 60,051,549 (11.67%) | 38,719,194 (6.69%) | 26,229,625 (7.75%) | -22,742,210 | 7,147,427 |

| read counts, sums over 10 sample words of W (hashes in shared-w-*.json) | class | today: W entries | H1: groups; members decoded | H2: piece documents; r_piece entries | no W: owner documents to read positions |
|---|---|---:|---:|---:|---:|
| small | middle | 870 | 482; 1,381 | 605; 932 | 605 |
| small | most_common | 483,604 | 278,452; 756,350 | 512,645; 826,571 | 486,833 |
| small | rare | 10 | 10; 27 | 634; 1,079 | 634 |
| real-wildchat | middle | 20 | 20; 23 | 228; 231 | 190 |
| real-wildchat | most_common | 236,391 | 232,851; 247,378 | 483,754; 493,000 | 250,967 |
| real-wildchat | rare | 10 | 10; 14 | 10; 10 | 10 |
| real-swe-smith | middle | 20 | 20; 1,360 | 30; 30 | 20 |
| real-swe-smith | most_common | 280,457 | 57,634; 889,304 | 892,151; 1,020,151 | 437,212 |
| real-swe-smith | rare | 10 | 10; 134 | 11; 29 | 11 |
