# Lead's predictions for the record comparison (written 4 Dec 2026, 19:02 ET, before the Sidekick started)

Candidates: L = a numbered event log with a view derived from it (the owner's D26). S = only the latest state of each item, each row stamped with the session's change counter, no log. H = the log, with the server folding a reader's missed events per item before sending.

- With live additions not saved (D29), L sends about two lasting events per item plus turn boundaries, and S sends one row per changed item. For a warm return after 1, 5 and 20 turns, L sends at most about 1.3 times the bytes of S, because a finished item's "finished" event carries the whole item anyway.
- H equals S in bytes and needs no change to what is saved.
- For a cold open, a jump and a second device, all three are the same: a window from the view or the rows.
- After a Router restart in mid-item, L can mark exactly which turns and items were open (the last number in the log); S needs an extra flag per row to do the same.
- If live additions were saved (grouped every 100 ms), L's catch-up bytes grow by the number of groups per item unless folded; S and H do not. That is the only case where L alone is clearly worse.
- Writes: S is cheaper per change (one upsert) than L (append plus view upsert), by less than a factor of two.
- Overall: nothing beats L with H's folding on return. The event log stays, and the "better, cohesive" answer is the log plus the rule that a reader past a bound gets folded state, not a different record. S remains the fallback if the log's size or write tail turns out to hurt.
