VERDICT: OPEN (test modes and planted bugs still run; nothing to fix now so far)

# Review of gate 3 of the tight pack: reading documents (ANU-157)

Interim. Finding so far, for the time before gate 5 publishes packs: a filter delete with `not` around a text
condition deletes packed traces that it must keep (`review/tests/review_pack_limits.rs`, `a_delete_with_not_around_a_text`).
