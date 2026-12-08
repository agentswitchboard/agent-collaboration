# Delivery 6 · The relay and its TypeScript are gone

Written by the Lead, 24 November 2026, 03:50 EST. Governed by `../../plan.md`. Inputs: `../../the-connection-to-central.md` and contract C8.

The owner, 23 November: "it's an envelope. Why does sign-in have to do anything other than making sure it's authenticated?"; "rip out the types"; "we do not need every request having typescript types when we should be using websocket"; to the checker: "make sure we remove typescript machinery and use websocket".

## Families, each moved onto the person's connection and its old form deleted in the same change

| Family | State |
| --- | --- |
| The four engine operations (health, the retired list, retry, discard) | **Deleted, not moved** (pull request 422): nothing in production called them. They return as calls on the person's connection only when a screen needs them |
| Approvals (list, read, answer) | not started; their tests, including the answer-versus-stop races, move with them |
| Workspaces (create, list, look up), allowing and withdrawing a machine, change records, revoking an enrollment | not started; together with sign-in's pages and the command line, which is why it is last: staging uses three of these today |
| The generated contract between central and sign-in | **open with the owner:** delete it, or shrink it to the three calls that stay sign-in's (provision an organization; push role changes and stamp renewal; decide a machine's token) |

## A requirement that must not be lost: WHO may do the engine operations

The relay carried the rule and its tests, and both are deleted with it. When any of the four comes back as a call on the person's connection, it carries the same rule (read from main before the deletion, the checker's inventory section 4):

| Operation | A person needs |
| --- | --- |
| engine health; the retired list | the read-audit permission |
| retry; discard | the repair-work permission **and a second factor from the last 15 minutes** |

The owner's D20 said a person reaches the engine screens through sign-in; D30 changed the route, not who may.

## What 422 leaves in production

The engine's four prepare functions, and ONE apply function for retry and discard (the command and the action in, the result out, with the two guard answers as they were on main: a failed guard on discard is a conflict; on retry it is "not found"). The apply function has no production caller until the person call exists; the engine's scenarios on both hosts call it, so they test the code the person call will use.
