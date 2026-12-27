# Tools

**What a person can do:** open or start a chat, ask for something that needs the Router, and get it, without knowing a tool's name.

```sh
node verification/observations/features/run.ts tools --target "$TARGET" --evidence "$EVIDENCE"
```

For every program the check starts a session with that person's own settings and plugins. In plain words it asks for a direct message and then for a post on the board.

| Check | It passes when |
| --- | --- |
| a new session starts and answers | the turn ends normally |
| its message arrives | the run's own mark is in the caller's inbox |
| the first tool it tried worked | the Router's record shows one call that sends, no fallback to the command line, and the message arrived |
| its board post can be read | Central finds the mark in the thread |
| it can be closed | the close is accepted |

**Why it is asked this way:** a script that names the tool and its arguments passes even when an agent in a real chat finds two sets of tools and picks the one that is refused.

**It does not show:** every tool. A changed tool also needs its own [component check](component-checks.md) or test. A chat that a person opens in a terminal has other settings than a session the Router starts. After a change to admission or to the tool set, ask the same thing once in a chat you opened yourself.
