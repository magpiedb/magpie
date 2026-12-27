**VERDICT (draft, the review is still running): GO ON AFTER THESE FIXES**

# Review of `claude/pack-search` (gate 6a)

So far: 21,600 questions against a real store, 0 wrong counts. Found so far: a panic when no thread can be made;
memory that `Limits::sets` does not bound; kept states with no bound. Details follow.
