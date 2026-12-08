# Evidence brief · how t3code keeps a session's history

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`), 26 November 2026, 06:12 EST. Read only. The owner is asking whether the Router's handling of session history is well designed (it keeps an in-memory copy of each agent session's events, invents turns for ACP agents, and rebuilds the copy from the agent's replay on every restore). He asked how **t3code** does this. I am writing him one page with diagrams and need facts with file and line.

Read the checkout at `/Users/shravansunder/code/opensource/agent-workspaces/t3code` (say its commit with `git -C … rev-parse HEAD` and its date). Read source and its own docs; no web needed. Do not write there.

## Questions

1. **What is a session here?** What the product calls it (thread, session, conversation, workspace), and which agent programs it drives (Codex, Claude Code, others). How it talks to each: an app-server, an SDK, ACP, a pty around the command-line program, something else.
2. **Who owns the history?** Does the product store its own copy of the conversation (which database, table or file; the schema), read the agent's own transcript, or both? Which one is the source of truth when they differ?
3. **The event model.** Its event or message types. Is there a "turn"? Who makes the ids for turns, messages and items: the product or the agent? Are they stable across a restart and a resume?
4. **Reopening.** What happens when the app restarts and when an old session is opened again: replay from its own store, re-read from the agent, ask the agent to resume? How a gap or an event it does not understand is handled.
5. **What the UI and other consumers read.** The shape of the read: a snapshot plus a stream, sequence numbers, a resync signal, pagination.
6. **Differences per agent**, if it supports more than one.
7. **Anything a designer should copy or avoid**: event sourcing, projections, checkpoints, ordering guarantees, normalising several agents into one model.

## Output

One file, `session-history-prior-art-t3code.md`, in your worktree's `tmp/2026-11-26-session-history/`. Lead with a five-line answer to "who owns the history, what is stored, how it is rebuilt". Then a table answering each question with file and line, each claim labelled: read in source, read in its docs, inferred, or not found (say where you looked). Then one small text diagram of the flow from agent to store to reader. Then one message to me with the path.
