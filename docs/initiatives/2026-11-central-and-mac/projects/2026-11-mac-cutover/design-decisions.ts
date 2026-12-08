import { defineRuling } from './design-sdk.generated.ts';

export default [
  defineRuling({
    "id": "D1",
    "title": "The machine's service manager starts our programs",
    "sources": [
      {
        "href": "index.html#D1",
        "excerpt": "B · The system's launcher starts it"
      }
    ],
    "statement": "launchd on a Mac (systemd later on Linux) starts each of our programs and brings one back after a crash. Nothing of ours is their parent.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "index.html#D1",
        "excerpt": "B · The system's launcher starts it"
      }
    }
  }),
  defineRuling({
    "id": "D2",
    "title": "The Host is commands, launches nothing and holds no logic",
    "sources": [
      {
        "href": "index.html#D2",
        "excerpt": "your lauchd is good for now then host is a cli"
      },
      {
        "href": "index.html#D2",
        "excerpt": "i dont what this to laukch subprocess it shodu be cotnorling staritn pcoess"
      }
    ],
    "statement": "The Host does not keep running, is the parent of no program and holds no session or harness logic. What remains is the install, status and upgrade commands.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "index.html#D2",
        "excerpt": "i dont what this to laukch subprocess it shodu be cotnorling staritn pcoess"
      }
    }
  }),
  defineRuling({
    "id": "D3",
    "title": "Mac now, Linux later, nothing about start-up hardcoded",
    "sources": [
      {
        "href": "index.html#D3",
        "excerpt": "point is make srue to use traits and dont hardcode thigns for startup and servcie boot etc"
      }
    ],
    "statement": "The Mac is built first. Registering a program with a service manager goes through one interface, so another system is an added implementation.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "index.html#D3",
        "excerpt": "point is make srue to use traits and dont hardcode thigns for startup and servcie boot etc"
      }
    }
  }),
  defineRuling({
    "id": "D4",
    "title": "What happens after a program stops",
    "sources": [
      {
        "href": "index.html#D4",
        "excerpt": "yes to all 3 your reocmmand let smvoe forwrd"
      }
    ],
    "statement": "A program that crashes is brought back automatically on the same version it was running. A program stopped on purpose stays stopped, including across a login, until it is started. Switching to a newer version is always an explicit command, and on the production install it needs the agreed words.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "index.html#D4",
        "excerpt": "yes to all 3 your reocmmand let smvoe forwrd"
      }
    }
  }),
  defineRuling({
    "id": "D5",
    "title": "One easy install command; how the program reaches a machine is open",
    "sources": [
      {
        "href": "index.html#D5",
        "excerpt": "it needs to krun on some startup after isntall"
      },
      {
        "href": "index.html#D5",
        "excerpt": "isntall with easy cli eveyrhting we need"
      }
    ],
    "statement": "One command on the machine installs everything needed, and the programs then run at start-up. Carrying the program to a machine over SSH is a later helper.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "index.html#D5",
        "excerpt": "isntall with easy cli eveyrhting we need"
      }
    }
  }),
  defineRuling({
    "id": "D6",
    "title": "One interface, which the daemon may use like the CLI",
    "sources": [
      {
        "href": "index.html#D6",
        "excerpt": "it mgiht use the mcp endpiotns too via the socket like cli."
      },
      {
        "href": "index.html#D6",
        "excerpt": "The same as the CLI: anything your account may do on this Mac (recommended)"
      }
    ],
    "statement": "Callers use one MCP interface. The AgentStudio daemon may use it as the CLI does, with no permission layer of its own. Connecting the daemon is not this work.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "index.html#D6",
        "excerpt": "it mgiht use the mcp endpiotns too via the socket like cli."
      }
    }
  }),
  defineRuling({
    "id": "D8",
    "title": "The Router side exposes nothing over Tailscale",
    "sources": [
      {
        "href": "index.html#D8",
        "excerpt": "we dont need this anymroe with central."
      }
    ],
    "statement": "The Tailscale exposure is removed from the Router side. Central is what is reached from outside.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "index.html#D8",
        "excerpt": "we dont need this anymroe with central."
      }
    }
  }),
  defineRuling({
    "id": "D10",
    "title": "The names",
    "sources": [
      {
        "href": "index.html#D10",
        "excerpt": "switchboard-router-cli and switchboard-router-host"
      },
      {
        "href": "index.html#D10",
        "excerpt": "call this harness provider proxy"
      },
      {
        "href": "index.html#D10",
        "excerpt": "Crates now; installed names in one later release of their own (recommended)"
      }
    ],
    "statement": "The session program is switchboard-router, its tools are switchboard-router-host and switchboard-router-cli, and the model-traffic program is the harness provider proxy. Installed names change in a later release of their own.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "index.html#D10",
        "excerpt": "switchboard-router-cli and switchboard-router-host"
      }
    }
  }),
  // weight: design
  defineRuling({
    "id": "D18",
    "title": "Claude's skills, commands and folder trust at the MCP interface join this work",
    "sources": [
      {
        "href": "index.html#D18",
        "excerpt": "the only place that lists them today"
      }
    ],
    "statement": "Before the app-server-shaped interface is removed, the MCP interface provides Claude's skills and commands, skill invocation, folder trust and model-bound effort.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "mac-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "The interface being retired is today the only place that lists Claude's skills and commands, invokes a skill as a skill and answers folder trust. Removing it without a replacement takes a working ability away. The owner was told on 21 November that it joins this work unless he moves it to Phase 2.",
      "decidedOn": "2026-11-21",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D29",
    "title": "The Mac side builds its types first, from the owner's entities",
    "sources": [
      {
        "href": "index.html#D29",
        "excerpt": "How do you build well if you don't have types?"
      }
    ],
    "statement": "Order of work on the Mac side: the entities of the 18 November session-control design with the session name and the machine; then types-only crates; then traits; then implementations and moves. One message between two freshly enrolled Macs proceeds in parallel on today's code. The carrier and ledger extraction planned for DEL-07 waits.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "mac-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "The owner said the types are necessary to build well. The types crate was on hold while other code moved, and the Mac-side entity list was mostly structure and not the entities of his 18 November design. An independent audit found the same.",
      "decidedOn": "2026-11-22",
      "sourceKind": "author"
    }
  }),
  defineRuling({
    "id": "D34",
    "title": "What the Phase 2 client may do over the local socket before the approval system exists",
    "sources": [
      {
        "href": "../2026-11-mac-side/decision-read-slice-admission.html#mac-cutover/D34",
        "excerpt": "Just build the approval system or some part to fit. Please don't do shortcuts"
      }
    ],
    "statement": "No interim rule. The approval system is built, in components, and the Phase 2 client is admitted through it. The Router does not serve the read slice on an unproven local socket in the meantime, and nothing is deployed until the approval work with central is done. The types, schema and watch records are built now; the serving step waits for the approval system.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-22",
      "source": {
        "href": "../2026-11-mac-side/decision-read-slice-admission.html#mac-cutover/D34",
        "excerpt": "Just build the approval system or some part to fit. Please don't do shortcuts"
      }
    }
  }),
  defineRuling({
    "id": "D35",
    "title": "Three isolated stateless MCP endpoints, one unified CLI, and thin domain port crates (pulled into M1)",
    "sources": [
      {
        "href": "../../work-logs/worklog-2026-11-28.html#mac-cutover-D35",
        "excerpt": "Review 84ee4b49, Option 3B"
      }
    ],
    "supersedes": "D6",
    "statement": "One Router process serves three isolated stateless MCP endpoints (/mcp/session, /mcp/coordination, and /mcp/workspace per 13 Nov R17 and ServiceManifest v4; legacy /mcp returns 404), while agent-collaboration stays one unified CLI routing each command group to its owning endpoint. Pulled into M1 as DEL-14 (Review 84ee4b49 Option 3B), extracting central-tool-port (with shared refusal/status leaf enums for an acyclic crate graph), switchboard-coordination-ports, and switchboard-workspace-ports, detaching switchboard-message-system and REAL_TEST_DEV from collaboration-protocol, tightening request_status on /mcp/workspace to require workspaceId, and updating all 8 host, client, provider, and inventory seams.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-28",
      "source": {
        "href": "../../work-logs/worklog-2026-11-28.html#mac-cutover-D35",
        "excerpt": "Review 84ee4b49, Option 3B"
      }
    }
  }),
  defineRuling({
    "id": "D36",
    "title": "PR #480 stays landed; remaining D35 follow-ons defer to M2 behind M1 staging",
    "sources": [
      {
        "href": "../../work-logs/worklog-2026-11-28.html#mac-cutover-D35",
        "excerpt": "PR #480 merged 28d8344ea; prioritize M1 Central + Sign-in staging cutover"
      }
    ],
    "statement": "The three isolated stateless MCP endpoints (/mcp/session, /mcp/coordination, /mcp/workspace), ServiceManifest v4, the three leaf port crates, and Board Tools landed in PR #480 (28d8344ea, v0.1.172) remain on main. Further D35/M2 cutover follow-ons defer to M2 so M1 focuses on direct segregated Central WebSockets, Sign-in DEL-19, Cloudflare a03 staging verification, and native Antigravity ACP.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-29",
      "source": {
        "href": "../../work-logs/worklog-2026-11-28.html#mac-cutover-D35",
        "excerpt": "PR #480 merged 28d8344ea; prioritize M1 Central + Sign-in staging cutover"
      }
    }
  }),
];
