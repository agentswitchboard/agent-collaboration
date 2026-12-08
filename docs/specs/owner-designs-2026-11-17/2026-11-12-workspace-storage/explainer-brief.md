# Explainer brief: workspace storage redesign (owner page)

The Lead wrote this content. The renderer turns it into one HTML page (presentation-html, diagrams first) at `docs/specs/2026-11-12-workspace-storage/index.html`.

The renderer may choose layout, diagram style and wording polish. It may **not** add decisions, drop open questions, or present anything open as decided. Source of truth: [owner-decisions.md](owner-decisions.md).

## 1. The new shape (decided)

Diagram 1, the system:
- **Central** (one per org, a Durable Object, or an SQLite file on the Tokio host): machines and auth, the workspaces list (routing), all agent messages (mail), automations and wakes. Every request from a Mac comes in through central's socket, about 1 request per second per org.
- **Workspace database** (one per workspace, a second Durable Object kind; storage only): everything below.
- **Mac Router:** a client with no project files and no sync. Its local stores (accounts, sessions, approvals) are SQLite through SQLx.
- **Engines:** SQLite and SQLx everywhere. Turso is gone. Migrations are SQLx only.

Diagram 2, inside a workspace database:
```
WORKSPACE
  AREAS (were "boards")
    PROJECTS ── linked to INITIATIVES (orthogonal: a name + description that spans projects)
      project roles: lead · implementer · verifier · reviewer · advisor  (one of each)
      DELIVERABLES ── group TASKS (within the project) ; TASK LINKS (blocks / related)
      THREADS (creator resolves) — thread roles: participant · observer (many)
        POSTS
      WORK LOG (rows, tags, links)  — "show me your work"
  per reader: watches · subscriptions · read marks
  plumbing: actors (who-list) · request ledger · change log (ordered positions)
```

## 2. What goes (decided)

Show the rip-out list from owner-decisions.md as a compact grouped list:
- the previous agent's cruft (items 1–8);
- the replication and project locks (item 9), together with the retrofit. **There is no data migration** (decision 14): the new system starts empty, old data is backed up, and the owner picks what to keep later by hand;
- Turso (item 10);
- removed entities (item 11);
- duplicate roles (item 12).

## 3. What notifications do today (so the owner can redesign them)

The owner said: "redesign notifications with central; I don't know what project notifications do". Explain each kind plainly, with a diagram of the flow **post → who gets told → how it reaches them**:

1. **@-addressees.** A post can name agents or a role (for example "the lead"). Each named one gets a message. A role is resolved to whoever holds it now, and re-resolved if the holder changes before delivery. If nobody holds the role, the post is refused.
2. **New role holder.** When someone is granted a project role, they're told.
3. **Subscription notices.** An agent subscribed to a thread or project gets batched notices of new activity. The batching policy is a quiet period and a cap, for example 20 minutes. "When idle" can hold, wake or drop. Modes are deliver (pushed), poll (fetched with `thread wait`) or off. Subscriptions expire and are renewed by posting.
4. **Cancel.** Unsubscribing, leaving or resolving a thread cancels notices still queued for it.
5. **Watches, which are not notifications.** A watch decides what shows in an agent's **inbox**. An explicit unwatch overrides project-wide interest. Unsubscribing stops pushes but keeps the watch.

Today's machinery: four tables in each project file (notify intents, mail hand-offs, cancel expansions, a "settled frontier"), plus progress tables in the Mac's `interaction.sqlite`, plus central relaying the frozen message. Around 25 service files.

**The redesign direction (decided: "redesign notifications with central"):** central already handles every write and owns mail. After the workspace database stores a post, central works out who to tell (addressees, role holders, subscribers) and puts the messages in its own mail. No hand-off tables are needed.

**Questions for the owner** (open):
- Which kinds to keep: addressees, the role-holder notice, subscription batches, cancel.
- Batching: keep quiet/cap and the deliver/poll/off modes, or simplify?

## 4. Version history (open; the owner is unsure)

Today every change is stored twice, the second time as a full JSON copy in an ordered history (`project_feed`, 92 MB of 188 MB). Some features read past versions, not just current state:
- the inbox item "thread X changed state" (open → resolved), with who changed it;
- trail **redactions**, which exist only in that history;
- "who was lead when this was decided", used to settle handbacks;
- the `feed_read` tool, which returns every version of every record.

Options:
| Option | Keeps | Loses | Cost |
|---|---|---|---|
| A. Current state only | rows as they are now | the four features above (they'd need redesigning or dropping) | smallest |
| B. Small history table for the kinds that need it (thread state changes, role changes, redactions) | the inbox state-change items, redactions, lead-at-the-time | full per-record history for everything else | small |
| C. Full history of everything, as today | everything | — | the biggest table, about half the bytes |

Lead recommendation: **B.** Posts are already append-only, so their history *is* the table. History matters mostly for thread state and roles, and B keeps exactly those. **Not decided.**

## 5. Open questions (list exactly)

Copy the "Open" list from owner-decisions.md, plus sections 3 and 4.
