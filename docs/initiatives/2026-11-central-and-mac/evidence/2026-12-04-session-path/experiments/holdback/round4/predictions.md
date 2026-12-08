# Predictions before measurements

- INFERRED — Live text and the action's durable cut need separate recovery predicates. Either can stay behind after Home finishes, and a successful command acknowledgment does not establish either predicate.
- INFERRED — A scoped read should help when the current association still carries control and has a blocked session stream. One replacement per recovery incident should help when the association cannot carry the read. Tying the replacement to a slot used earlier will strand a later incident.
- INFERRED — No finite sequence of attempts can guarantee progress over sustained loss. A stale view should preserve the last verified cut, name what is missing, and make an explicit retry available without duplicating the action.
- INFERRED — A 2 MB tool result and a 300 kB message will both stop with whole-item credit. Bounded block staging should keep credit moving and resume from the largest validated contiguous byte prefix on a new connection.
- INFERRED — Staged bytes can end inside a UTF-8 character. The wire byte prefix and the decoded or published prefix need distinct positions. Partial staged data should stay out of a stock client response that promises a complete item.
