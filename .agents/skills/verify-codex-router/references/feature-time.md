# Time

**What a person can do:** say that something should happen later, and it happens later.

```sh
node verification/observations/features/run.ts time --target "$TARGET" --evidence "$EVIDENCE"
```

A session of every program is started and left with nothing to do. A wake for the next five-minute mark asks it for a message. After that a schedule does the same and is switched off again.

| Check | It passes when |
| --- | --- |
| a session is there to be woken | the turn ends normally |
| a wake is delivered and acted on | its mark arrives in the caller's inbox |
| a schedule runs | its mark arrives in the caller's inbox |
| it can be closed | the close is accepted |

**It does not show:** a session that was unloaded in between, a Mac that slept or was offline at the time, or a repeating schedule's second run. The timing rules themselves have component checks: [wakes](s4a-wakes.md) and [schedules](s4b-schedules.md).
