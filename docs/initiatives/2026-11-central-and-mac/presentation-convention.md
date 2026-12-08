# Central and Mac page convention

Use the same reading path at both levels. Open a map node to inspect its details beside the map. Follow the link in that sidebar when you need the full page.

| Page | First view | Detail |
| --- | --- | --- |
| Initiative home | Mermaid project sequence. Each node shows project activity. The compact table shows project, activity, accepted core deliverables and the number of owner choices. | A project node opens its summary in the right sidebar. The project name and the sidebar link lead to that project's overview. Cross-project decisions, dated work logs and historical pages have their own links. |
| Project overview | Mermaid deliverable DAG, core acceptance count, and a status key. Arrows go from prerequisite to dependent. | A deliverable node opens its current state, dependencies, work items, checks and full-deliverable link in the sidebar. A compact list is the fallback. The typed overview provides registered design files, pending decisions, all decisions and dated work logs. |
| Decisions page | Demistify's typed decision sections. Open choices and agent decisions awaiting review come before the collapsed decision history. | One `ex-section-item record="…"` per local decision. A choice uses `ex-choice`. Demistify supplies the title, outcome, state and date. Fold the source notes and keep the original evidence anchors. |

## What drives the views

- Register each project overview in `design.ts`. The initiative home links to that overview. Project overviews link to their registered Requirements, Specification, Program Design and Verification Design. Where a project has a single design page, link to it and show the documents that exist. Historical records folders stay reachable from history and evidence.
- Derive deliverable progress from accepted core deliverables divided by all core deliverables. Put the exact fraction beside the compact ring in the initiative table. Ring diameter and label alignment stay the same for counts such as `0/4`, `16/16` and `999/999`.
- Use the typed project and deliverable records for delivery state. Current activity such as **Active** or **Paused** is maintained separately. A project can be active while a deliverable is paused. The deliverable generators read [paused.json](tooling/paused.json) for the recorded pauses.
- Use the same named state and semantic tone in each deliverable node, sidebar card and status key. Keep status in the text as well as in the color. Keep the source-derived arrows and use the sidebar for dependencies that need explanation.
- On an overview, show open owner choices and agent decisions awaiting review. Reviewed or settled decisions live behind **All decisions**. Record an agent decision's `authority.ownerReview` only when there is evidence of an owner review. For decisions owned on another page, link there and preserve the single typed placement.
- Put dated logs in the initiative's [work logs](work-logs.html) or the owning project. Register a real log page in `design.ts` and set its date in `workLogs` using the page ID. Show the generated links.

## Before handing back a page

Run `demistify initiative check docs/initiatives/2026-11-central-and-mac --site-root docs --write` with the matching CLI. Run the [overview audit](tooling/check-overview-convention.mjs) after regeneration. When changing presentation, check the served page at desktop and 390 CSS px in both themes. Open a project node and a deliverable node, verify their right-side details and onward links, and follow a decision source link into its disclosure.

The current release uses the [shared local stylesheet](overview-layout.css) to hide the redundant generated deliverable grid when the page already has the DAG. The compact table styling also lives there. The product component can take over when it supports this composition explicitly.
