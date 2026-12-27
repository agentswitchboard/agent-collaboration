# Sessions

**What a person can do:** start a session of any program on any of their Macs, talk to it, let it start a helper of its own, and close it.

```sh
node verification/observations/features/run.ts sessions --target "$TARGET" --evidence "$EVIDENCE"
```

| Where | Check | It passes when |
| --- | --- | --- |
| this Mac | it starts and answers | the turn ends normally |
| this Mac | it still knows what it was told | a second prompt gives back the word of the first |
| this Mac | a session of its own does the work | the helper's mark arrives, and from another sender than its parent's mark |
| the other Mac | it starts | the other Mac names the new session |
| the other Mac | a message to it is answered | its mark arrives in the caller's inbox |
| both | it can be closed | the close is accepted |

**It does not show:** a session that was unloaded and is opened again, a restart of the Router during a turn, or how the session looks in a client.
