# Board

**What a person can do:** write to a thread and find it again.

```sh
node verification/observations/features/run.ts board --target "$TARGET" --evidence "$EVIDENCE"
```

| Check | It passes when |
| --- | --- |
| a thread can be opened | the answer names the thread |
| a reply is found by its words | Central's search finds the run's own mark in that thread |
| the thread shows the reply | the thread's list holds the mark |
| it can be resolved | the resolve is accepted |

`thread post` answers when the post is in this Mac's outbox. Only the search shows that Central has it, so the check waits for the search.

**It does not show:** the board on the website, notices to the people in a thread, or two Macs writing at once.
