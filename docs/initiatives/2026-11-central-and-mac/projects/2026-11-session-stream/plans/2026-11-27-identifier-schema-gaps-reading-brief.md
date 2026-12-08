# Reading brief · identifier schemas that say less than their readers

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`, Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 27 November 2026, 01:02 EST. Reading for a later build piece. Nothing is built from this brief.

## Why

The session read contract is on main (`17af688ec`, `crates/switchboard-session-payloads/contracts/`). Its manifest lists two identifier types it inherits from `workspace-ids` whose published schemas are looser than their Rust readers: `SessionOperationId` (the schema is a bare string; the reader requires a canonical lower-case UUIDv7) and `SessionId` (the schema is a string with a description; the reader refuses empty, more than 4,096 UTF-8 bytes, and NUL). A client that generates from the schema therefore accepts values the Router refuses. The fix is in `workspace-ids`, which many crates and several published contracts use, so I need to know what moves before anyone touches it.

## Role

You read source at `origin/main` `17af688ecdf378de9a2caf2e328509879e6df409` and report with file and line. No product changes, no builds, no tests, no agents, no Python. One Markdown file under `tmp/2026-11-27-identifier-schema-gaps/` in your worktree.

## What to find

1. **Every identifier type in `crates/workspace-ids`**, as one table: the type; what its Rust reader enforces (constructor, `TryFrom`, `Deserialize`), with the line; what its `JsonSchema` says today, with the line and how it is produced (derive, attribute, hand-written); and whether the two agree, the schema is looser, or the schema is stricter. `MachineId` already carries a UUIDv7 pattern: show how, since that is the house form to follow.
2. **Where each looser type's schema is published.** Every tracked schema, TypeScript export, snapshot or fixture in the repository that contains it (path, and the test that pins its bytes or structure). Mark which of those leave the repository: sign-in's generated types, the session read contract, the observation schema, the approval request protocol's TypeScript, anything a client generates from.
3. **What would change if each looser schema stated its reader's rule**, in the house form (`pattern`, `minLength`, `x-maxUtf8Bytes` as `fleet-identity-protocol` and the session payloads crate state them): the list of tracked files whose bytes would change, by crate, and for each whether a test regenerates it under an update variable or it is written by hand.
4. **Who could break.** Any reader in the repository, in `verification/`, or a known consumer's generator that would refuse a value it accepts today, or that does not know `x-maxUtf8Bytes` or a `pattern` on these types. For TypeScript exports: whether the export tool carries schema keywords at all, or only types.
5. **Whether the rule belongs to one piece or several.** Which types can be tightened without touching a contract another repository already copies, and which cannot.

## Checks before you send

1. Three of your rows found again by a plain text search.
2. For each "would change" file, the test or command that regenerates it is named, or "written by hand".
3. Every "not found" says what you searched for and where.

One message to the Lead with the file's path and, in the message: how many identifier types are looser in schema than in reader, and how many tracked files would change.
