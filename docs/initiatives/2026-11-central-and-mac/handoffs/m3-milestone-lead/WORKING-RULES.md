# Working rules

Copied from the design Lead's handoff brief of 6 Dec 20:10 ET. Where a rule has a recorded source, it is named.

## The owner's rules

| Rule | Source |
| --- | --- |
| Design pages for him lead with pictures, in plain words, and are short. | owner-words.md, 2 Dec 22:19 ("There's a lot of text, not enough diagrams at all"), 6 Dec 06:10 to 06:20, 6 Dec 11:41 |
| Owner questions are typed choices shown with Demistify decision components, never hand-written tables. | owner-words.md, 6 Dec 19:09 ("In future use decision components for these kinds of things"), 19:48, 19:49 |
| Nothing design-shaped reaches him unchecked by a different-lineage model. | owner-words.md, 4 Dec 20:10; 6 Dec 10:30; 6 Dec 11:55 |
| Quote him with spelling fixed. | Brief |
| Read the clock (`date`) before writing a time. | Brief |

## Staffing he set

Lead: Gemini Neon. Implementers: Claude Opus. Verifiers: OpenAI Sol. Reviewers: Sol or Neon; a Neon Lead's own plan or design is reviewed by Sol. Source: owner-words.md, 6 Dec 20:10 ("in general the lead will be Neon, Opus implementers, Sol verifiers and Sol or Neon reviewers"); the Sol-for-a-Neon-Lead rule is the brief's.

## Safety

- No commits, pushes, merges or tags without him.
- No Fly run without his say (owner-words.md, 5 Dec 10:18: creating a Fly VM is on his account).
- Never write the spare Mac's address; call it "the spare Mac" ([SUNCLAW.md](../../../../../tmp/2026-12-04-experiments/SUNCLAW.md)).
- Sign every Rust binary before running it on this Mac: `scripts/cargo_debug_signing_runner.sh --sign-only <executable>`; `codesign -dv` must show `TeamIdentifier=974QD84WVC` ([SIGNING.md](../../../../../tmp/2026-12-04-experiments/SIGNING.md); owner-words.md, 5 Dec 10:00 and 6 Dec 10:18).
- No forks of quiche, tokio-quiche or quinn (owner-words.md, 5 Dec 10:28, 10:29).
- The OpenCode TUI stays unchanged; plugins only (owner-words.md, 5 Dec 13:49).
- Made-up content in experiments.
- Private things stay out of web queries.

## Tooling

- The plain Demistify `pnpm dlx` URL runs a cached 1.48. Use the hash-pinned 1.49.0 URL:
  `NODE_OPTIONS=--max-old-space-size=12288 pnpm --silent dlx https://demistify.getagentstudio.dev/v1/demistify-cli-69cebbd0239b16f77af2255df4580ff03ac5eaf6a0df415f2290543c58a61982.tgz initiative check docs/initiatives/2026-11-central-and-mac --site-root docs` (never `--write`). Same URL with `initiative status` also exists; it refuses to run while records are being edited.
- Refresh generated views only with `bash tmp/2026-12-06-demistify-convert/refresh-generated.sh`.
- The check needs `NODE_OPTIONS=--max-old-space-size=12288`.
- Central DMs do not push into interactive sessions: poll `agent-collaboration message inbox --json`.
- A Sol turn ends if it calls an MCP tool: brief Sols to use the shell only.
- OSS sources are under `~/code/opensource` (do not clone).

## Existing helper sessions

codex-local unless said.

| Role | Session |
| --- | --- |
| Independent reviewer (no authoring history; keep it that way) | `01a24c29-c422-7523-b542-8dcb285f31f9` |
| Partner Sol | `01a2464b-1124-7550-82f6-b1f191e21b4c` |
| Link experimenter | `01a24443-227c-72a3-83b0-514cad453625` |
| Demistify Sol | `01a24d81-6cb3-7410-a9a9-e3a3111c40df` |
| Gemini checker (antigravity-local) | `c5fa5775-ee28-4292-af88-1aa46947a6ab` |
| Initiative Lead (antigravity-local) | `f5afce79-a3af-4a2e-98ee-fdcc508b2c07` |
