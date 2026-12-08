import centralFoundation from './projects/2026-11-central-foundation/design.ts';
import centralBoard from './projects/2026-11-central-board/design.ts';
import macFoundation from './projects/2026-11-mac-foundation/design.ts';
import harnessContract from './projects/2026-11-harness-contract/design.ts';
import linkCalls from './projects/2026-11-link-calls/design.ts';
import peopleWithoutRelay from './projects/2026-11-people-without-relay/design.ts';
import staging from './projects/2026-11-staging/design.ts';
import sessions from './projects/2026-11-sessions/design.ts';
import sessionStream from './projects/2026-11-session-stream/design.ts';
import daemonGatewayTui from './projects/2026-11-daemon-gateway-tui/design.ts';
import iphoneClient from './projects/2026-11-iphone-client/design.ts';
import messages from './projects/2026-11-messages/design.ts';
import boardTools from './projects/2026-11-board-tools/design.ts';
import wakes from './projects/2026-11-wakes/design.ts';
import schedulesAndRuns from './projects/2026-11-schedules-and-runs/design.ts';
import notices from './projects/2026-11-notices/design.ts';
import workspaceCollaboration from './projects/2026-11-workspace-collaboration/design.ts';
import frontDoor from './projects/2026-11-mac-cutover/design.ts';
import approvals from './projects/2026-11-approvals/design.ts';
import centralPath from './projects/2026-11-central-path/design.ts';
import macSide from './projects/2026-11-mac-side/design.ts';
import signIn from './projects/2026-11-sign-in/design.ts';
import firstMessage from './projects/2026-11-first-message/design.ts';
import linkAndMacCore from './projects/2026-11-link-and-mac-core/design.ts';
import decisions from './initiative-decisions.ts';
import identities from './agents-identity.ts';

export default {
  projects: {
    'central-foundation': {
      design: centralFoundation,
      number: 0,
      achieves: "Central stores and runs its work in one transaction per write, and a Mac logs in to it through sign-in.",
      acceptance: "Accepted: all sixteen of its deliverables are accepted.",
    },
    'central-board': {
      design: centralBoard,
      number: 0,
      achieves: "Central stores and serves workspace board, work-log, and mail operations on both Tokio and Cloudflare, with remaining FleetRuntime moves tracked explicitly.",
      acceptance: "All 43 workspace and 6 mail operations pass cross-host Tokio and Cloudflare verification (run receipt currently open), with FleetRuntime S5 and S6 proofs tracked in DEL-02.",
    },
    'mac-foundation': {
      design: macFoundation,
      number: 0,
      achieves: "The session store and the session events are crates of their own, and a watcher is told where the kept history ends.",
      acceptance: "Accepted: both deliverables were accepted on 21 and 22 November.",
    },
    'harness-contract': {
      design: harnessContract,
      number: 2,
      achieves: "One session controller, outside the Host, talks to every harness through one small trait: Claude through its SDK, Codex through its app-server, Cursor and Antigravity through ACP.",
      acceptance: "One real send crosses the trait on each of the four harnesses, and a steer on Claude is added after the next tool call without cutting an answer short.",
    },
    'link-calls': {
      design: linkCalls,
      number: 1,
      achieves: "The Mac makes a typed call to central and answers one from central, and its run is registered after every welcome.",
      acceptance: "On staging, one call each way including a lost answer, and a refused call when the run is not registered.",
    },
    'people-without-relay': {
      design: peopleWithoutRelay,
      number: 1,
      achieves: "Everything a person does goes to central on their own websocket, and the signed relay through sign-in is deleted.",
      acceptance: "On staging, each action from the browser and from the command line; then the relay's files and its generated TypeScript are gone from main.",
    },
    staging: {
      design: staging,
      number: 1,
      achieves: "Both staging pairs are up, and agents can run the checks without the owner.",
      acceptance: "A full run on each pair that the owner did not have to sign in for.",
    },
    sessions: {
      design: sessions,
      number: 2,
      achieves: "Every session the Router runs is registered with central once, and central checks the session, not only the Mac, when something is sent to it.",
      acceptance: "On staging, start a session on each harness and see it in central; end it and see it end; send to a session that does not exist and be refused.",
    },
    'session-stream': {
      design: sessionStream,
      number: 3,
      achieves: "Every session the Router runs is one typed, numbered stream that the Router saves as it happens and any client reads by number, live or later.",
      acceptance: "Map cut approved (initiative/D127); detailed M3/M4 specification and verifier proof pending: M3 reading side (SQLite storage, batched streaming saves, search DEL-13, restart readback without starting the agent, and live follow over Claude ACP, Cursor, and Antigravity), M4 driving and durable receipts (DEL-15, DEL-16), and M5e old-session retention (DEL-17).",
    },
    'daemon-gateway-tui': {
      design: daemonGatewayTui,
      number: 3,
      achieves: "The client path from agentstudio-daemon through the local TUI gateway into agentswitchboard-tui renders Router-published recorded turns in Stage 1 and live admitted turns over /mcp/session in Stage 2 (D109), and grows through driving (M4), transport hardening (M5d), many-to-many topology (M5e), and thin-link phone qualification (M7) (D127).",
      acceptance: "Map cut approved (initiative/D127); detailed M3/M4 specification and verifier proof pending: M3 two-Mac read/scroll/switch/search with Central introduction (DEL-01..04, DEL-07, DEL-08), M4 TUI driving and Central Person WS approvals (DEL-05, DEL-11), M5d roaming/lossy transport hardening (DEL-06), M5e many-to-many topology (DEL-09), and M7 thin-link phone qualification (DEL-10).",
    },
    'iphone-client': {
      design: iphoneClient,
      number: 7,
      achieves: "Native iPhone client stub (registered per initiative/D127) watching, searching, driving, and approving sessions over thin or roaming mobile links.",
      acceptance: "Stub (M7): an iPhone client on a thin or roaming cellular link watches, searches, drives, and approves sessions across the fleet over the thin-link qualified daemon-gateway protocol and Central Person WebSocket.",
    },
    messages: {
      design: messages,
      number: 1,
      achieves: "The owner's table of 19 November holds for every harness, and the sender reads what happened, including 'not seen'.",
      acceptance: "The journey of the First message design on staging, for Claude, Cursor and Codex, idle and running, with the sender's reading in each case.",
    },
    'board-tools': {
      design: boardTools,
      number: 2,
      achieves: "Agents read, list, search, post, resolve, leave, create, join, and inspect workspaces, threads, work trails, and request status over Central through MCP and CLI.",
      acceptance: "Every carried board tool runs end to end through MCP and CLI over CentralToolPort with typed refusals, pending overlay, and staging proof.",
    },
    wakes: {
      design: wakes,
      number: 2,
      achieves: "Agents set, list, inspect, and cancel wakes through Central, and Central delivers fired wakes across Macs with cache keep-warm support.",
      acceptance: "An agent on one Mac sets a wake that fires on Central, arrives on the target Mac across the link, and reports its delivery outcome.",
    },
    'schedules-and-runs': {
      design: schedulesAndRuns,
      number: 2,
      achieves: "Agents create, manage, and inspect recurring schedules and run logs over Central without silent drops.",
      acceptance: "A recurring schedule created through the Mac fires across Central, records its run log, and can be listed, inspected, and disabled.",
    },
    notices: {
      design: notices,
      number: 2,
      achieves: "Board and system notices follow caller cadence and isolate any bad notice without stalling delivery to other sessions.",
      acceptance: "A malformed or failing notice is isolated while healthy notices continue delivering on cadence across Macs.",
    },
    'workspace-collaboration': {
      design: workspaceCollaboration,
      number: 2,
      achieves: "Workspaces collaborate bilaterally for cross-workspace DMs and invited threads with three-checkpoint live enforcement, and actor_identities separates persons, machine sessions, Switchboard bots, and later external bots.",
      acceptance: "Bilateral workspace_collaborations (Proposed -> Active -> Revoked), O(1) workspace_shared_threads, three CentralObject checkpoints, and single-home actor_switchboard_bots pass on Tokio and Cloudflare.",
    },
    'mac-cutover': {
      design: frontDoor,
      number: 3,
      achieves: "Three isolated stateless MCP endpoints (/mcp/session, /mcp/coordination, /mcp/workspace) behind thin domain port crates and one unified CLI replace the old interfaces, the old identities, and the Tailscale exposure.",
      acceptance: "Every call routes through its owning MCP endpoint (legacy /mcp returns 404) and unified CLI on a fresh install; then a list of what is deleted from main, and the four database files and nothing else on disk.",
    },
    approvals: {
      design: approvals,
      number: 3,
      achieves: "A harness asks, central holds the request, a person or a parent session answers, and the Mac applies the answer once.",
      acceptance: "On each staging pair, one approval asked on a real session and answered from the browser, and one answered by a parent session.",
    },
    'central-path': {
      design: centralPath,
      number: 3,
      achieves: "Not a project with work of its own. A records folder from the cut by Lead's lane of 20 and 21 November: it keeps three decisions that other projects cite. It has no deliverables.",
    },
    'mac-side': {
      design: macSide,
      number: 3,
      achieves: "Not a project with work of its own. A records folder from the cut by Lead's lane of 20 and 21 November: it keeps nineteen decisions and older pages that other projects cite. It has no deliverables; its work moved to the numbered projects.",
    },
    'sign-in': {
      design: signIn,
      number: 3,
      achieves: "Not a project with work of its own. A records folder from the cut by Lead's lane of 20 and 21 November: it keeps twelve decisions about sign-in that other projects cite. It has no deliverables.",
    },
    'first-message': {
      design: firstMessage,
      number: 3,
      achieves: "Not a project with work of its own. A records folder: the design of one message between two Macs and three decisions. It has no deliverables; the journey is checked in the messages project.",
    },
    'link-and-mac-core': {
      design: linkAndMacCore,
      number: 3,
      achieves: "Not a project with work of its own. A records folder: how a message leaves one Mac and reaches a session on another, with six decisions. It has no deliverables.",
    },
  },
  decisions,
  identities,
  pages: ['archive/index.html'],
  reader: {
    "directories": {
      "projects": "projects-directory.html",
      "milestones": "milestones-directory.html",
      "decisions": "decisions-directory.html",
      "workLogs": "work-log-directory.html"
    },
    "decisionPages": [
      "decisions.html",
      "decisions-2026-11-30-m2-unblock.html",
      "decisions-2026-12-01-owner-review.html",
      "decisions-2026-12-02-owner-review.html",
      "decisions-2026-12-04-evening-review.html",
      "decisions-2026-12-04-owner-review.html",
      "decisions-2026-12-05-owner-review.html",
      "decisions-2026-12-06-evening-review.html",
      "decisions-2026-12-06-non-m3-owner-review.html",
      "decisions-2026-12-06-owner-review.html"
    ],
    "milestonePages": [
      "milestones.html"
    ],
    "workLogPages": [
      "archive/work-logs/work-log-2026-11-22-central-lead.html",
      "archive/work-logs/worklog-2026-11-23.html",
      "archive/work-logs/worklog-2026-11-24.html",
      "archive/work-logs/worklog-2026-11-26-evening.html",
      "archive/work-logs/worklog-2026-11-26.html",
      "work-logs/2026-11-30-prod-cutover-and-m2-kickoff.html",
      "work-logs/2026-12-01-initiative-worklog-and-decisions-full-account.html",
      "work-logs/2026-12-01-initiative-worklog-and-decisions.html",
      "work-logs/2026-12-02-initiative-worklog-full-account.html",
      "work-logs/2026-12-02-initiative-worklog.html",
      "work-logs/2026-12-02-m2-worklog-full-account.html",
      "work-logs/2026-12-02-m2-worklog.html",
      "work-logs/2026-12-04-initiative-worklog-full-account.html",
      "work-logs/2026-12-04-initiative-worklog.html",
      "work-logs/2026-12-06-initiative-worklog.html",
      "work-logs/worklog-2026-11-25.html",
      "work-logs/worklog-2026-11-27.html",
      "work-logs/worklog-2026-11-28.html"
    ],
    "workLogs": [
      {
        "id": "m3-m4-design-2026-12-06",
        "title": "M3/M4 design · 6 December work log",
        "date": "2026-12-06",
        "lead": "m3-m4-lead",
        "scope": {
          "kind": "project",
          "project": "session-stream"
        },
        "projects": [
          "session-stream",
          "daemon-gateway-tui"
        ],
        "milestones": [
          "M3",
          "M4"
        ],
        "page": "projects/2026-11-session-stream/work-log-2026-12-06.html",
        "entries": []
      },
      {
        "id": "initiative-2026-12-06",
        "title": "6 December Initiative Work Log",
        "date": "2026-12-06",
        "lead": "initiative-lead-2026-12",
        "scope": {
          "kind": "initiative"
        },
        "projects": [],
        "milestones": [],
        "page": "work-logs/2026-12-06-initiative-reader.html",
        "fullAccount": "work-logs/2026-12-06-initiative-worklog-full-account.html",
        "entries": [
          {
            "id": "owner-choices-at-cutoff",
            "section": "decide",
            "references": [],
            "evidence": [
              {
                "page": "work-logs/2026-12-06-initiative-worklog.html",
                "fragment": "decide"
              }
            ]
          },
          {
            "id": "changes-at-cutoff",
            "section": "changes",
            "references": [],
            "evidence": [
              {
                "page": "work-logs/2026-12-06-initiative-worklog-full-account.html",
                "fragment": "entry-il-central-gap"
              }
            ]
          },
          {
            "id": "merged-router-change",
            "section": "done",
            "references": [],
            "evidence": [
              {
                "page": "work-logs/2026-12-06-initiative-worklog-full-account.html",
                "fragment": "entry-il-pr524-merged"
              }
            ]
          },
          {
            "id": "hosted-check-at-cutoff",
            "section": "verified",
            "references": [],
            "evidence": [
              {
                "page": "work-logs/2026-12-06-initiative-worklog-full-account.html",
                "fragment": "entry-ver-pr524"
              }
            ]
          },
          {
            "id": "work-trail-visibility",
            "section": "unverified",
            "references": [],
            "evidence": [
              {
                "page": "work-logs/2026-12-06-initiative-worklog-full-account.html",
                "fragment": "entry-il-central-gap"
              }
            ]
          }
        ]
      }
    ]
  },
};
