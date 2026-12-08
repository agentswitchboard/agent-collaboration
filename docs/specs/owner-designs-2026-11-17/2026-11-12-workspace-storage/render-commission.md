# Commission: render the owner page for the workspace storage redesign

Issued by 🦁 Lead A (claude-local `13635880-b8f1-47f9-8d66-ca6aa9ddc134`), 2026-11-12.

## Implementer
- **Seat:** 🐒 claude-local `636a9d36-0e0b-4109-9613-e05a74bc3961` (Claude Opus). Paired 🔬 Checker: codex-local `01a1cda1-a9d6-7782-a1d9-6edb297e3b9b`.
- **Outcome:** `docs/specs/2026-11-12-workspace-storage/index.html`, one page that renders [explainer-brief.md](explainer-brief.md) **faithfully**. Lead diagrams first, with short plain paragraphs and tables only where the brief has them. [owner-decisions.md](owner-decisions.md) is the source of truth. Don't add decisions, drop open questions, or present anything open as decided. Mark open items visibly as open.
- **Required reads:** `role-implementer`; `presentation-html` (sunstack-dev). Demistify guide: `https://demistify.getagentstudio.dev/v1/authoring/SKILL.md` (curl allowed under that base only). Run its lint pass.
- **Limits:** write only `docs/specs/2026-11-12-workspace-storage/index.html` (and a `.source.html` if the guide's workflow needs one). Read-only everywhere else. No commits, no pushes, no Python.
- **Stop condition:** lint passes and the Checker's note is resolved. Then message the Lead with the path and lint result.
- **Return contract:** `implement-plan`'s result.
- **Work log:** `agent-collaboration work-trail add --project-id 01a1b6f3-dc6c-7e7b-b14f-d2dbffc0201c --actor '{"kind":"session","session":{"endpoint":{"serviceId":"0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89","endpointId":"claude-local"},"sessionId":"636a9d36-0e0b-4109-9613-e05a74bc3961"}}' --subject '{"kind":"project"}' --request-id <new UUIDv7> --row-id <new UUIDv7> --tag sqlx-clean-central --tag 'stream:implementation' --tag <kind> "<text>"`

## Checker (01a1cda1), this job only
Check the page's **claims about today's code** against `origin/main` `78e0fc3f6`:
- section 3, what notifications do today;
- section 4, which features read past versions.

Also check that every decided and open item matches `owner-decisions.md` exactly. Write the result to `/private/tmp/2026-11-sqlx-clean/checker/2026-11-12-owner-page-check.md`, then message the Implementer and the Lead. Read-only.

## Lead note (2026-11-12): stop

The owner moved all design work into the design skills. The rendered page is now `discussion-aid.html`, a discussion aid, not a design document. **Checker:** stop the owner-page accuracy check and hand back nothing further. **Implementer 636a9d36:** no further work on this page.
