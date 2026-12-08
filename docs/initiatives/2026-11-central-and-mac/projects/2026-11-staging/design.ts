import { defineDesign, defineNeed, defineRule, defineCheck } from './design-sdk.generated.ts';

export default defineDesign({
  // Recorded 2026-12-06 by the M0/M1 Lead (claude-local baaccc59) from the Staging Lead's receipts:
  // Lead acceptance, Verifier report and clean independent review in the design checkout's
  // tmp/2026-12-02-del08-* and tmp/2026-12-02-del09-*; switchboard PR #39 merged c1e5d369.
  "acceptances": [
    {
      "deliverableId": "DEL-08",
      "build": "64d62af135907e3b4ac9450e3774508f16c100f5",
      "evidence": "plans/2026-12-02-del-08-self-hosted-pair-one-command.html#receipt-del-08"
    },
    {
      "deliverableId": "DEL-09",
      "build": "2852164aa9d5648433c9dc06d1e736938e15e26b",
      "evidence": "plans/2026-12-02-del-09-staging-turnstile-off.html#receipt-del-09"
    },
    // 2026-12-07, M0/M1 Lead baaccc59, under the owner's waiver for already-merged M0/M1 work. DEL-02: a02 T1-T4
    // (staging-progress) plus the v0.1.180 run, Verifier codex-local 01a24535. DEL-04: V15 at PR #36 head, V8's
    // Tokio half at 57897750, accepted by the Initiative Lead on 3 Dec. DEL-01, DEL-03, DEL-05, DEL-06 and DEL-07
    // stay unaccepted; their records name each open case.
    {
      "deliverableId": "DEL-02",
      "build": "6766fecb1dd175a9979401e2e862b313edbb6122",
      "evidence": "v0.1.180-cutover-readiness.md"
    },
    {
      "deliverableId": "DEL-04",
      "build": "6abce3b6f8ffb168e7636a457bdbe26832559e22",
      "evidence": "../../work-logs/2026-12-04-initiative-worklog-full-account.html#entry-01a23b17-dd62-7680-bc89-d0ad60cedd7e"
    }
  ],
  "pages": [
    { "id": "overview", "title": "Staging", "href": "overview.html", "icon": "cloud" },
    { "id": "home", "title": "Staging", "href": "index.html", "icon": "cloud" },
    { "id": "initiative", "title": "Central and the Mac: the initiative", "href": "../../index.html", "icon": "folder" },
    { "id": "decision-who-agents-sign-in-as", "title": "For you: who agents sign in as on staging", "href": "decision-who-agents-sign-in-as.html", "icon": "key" },
    { "id": "plan-del-04", "title": "Plan: DEL-04, the Node sign-in host on a real Tokio pair", "href": "plans/2026-12-01-del-04-tokio-pair.html", "icon": "cloud" },
    { "id": "verification", "title": "Staging: verification design", "href": "verification.html", "icon": "cloud" },
    { "id": "plan-del-09", "title": "Plan: DEL-09, sign-in's staging-only Turnstile-off option", "href": "plans/2026-12-02-del-09-staging-turnstile-off.html", "icon": "cloud" },
    { "id": "plan-del-07", "title": "Plan: DEL-07, staging checks that agents run without the owner", "href": "plans/2026-12-02-del-07-agent-run-staging.html", "icon": "cloud" },
    { "id": "plan-del-08","title": "Plan: DEL-08, the self-hosted pair with one command", "href": "plans/2026-12-02-del-08-self-hosted-pair-one-command.html", "icon": "cloud" }
  ],
  "mapGroups": [],
  records: [
  defineNeed({
    "id": "N1",
    "title": "Two isolated stagings to prove M1 messaging and M2 Wakes & Cross-Mac Session Creation before prod cutover",
    "statement": "Two stagings (a02 Tokio on Sunclaw and a03 Cloudflare Workers) run final code on fresh storage separate from production, proving M1 cross-Mac messaging and, per initiative/D113, M2 Goal #1 (Wakes on real Claude/Cursor/Antigravity ACP sessions with Hop 1 MCP proof & Central-authenticated create_admitted) plus Goal #2 (Cross-Mac CreateSession over CallMac) before prod Central cutover and Homebrew v0.1.180."
  }),
  defineRule({
    "id": "R1",
    "title": "Each pair starts with storage nothing else has used",
    "statement": "Both of a pair's entries reach the same new central storage, the workspace stores are the new public Worker's, sign-in's database is new, and no storage that existed before is read or written.",
    "governedBy": [
      "initiative/D6",
      "D2",
      "D3"
    ],
    "reliesOn": [
      "A2"
    ],
    "serves": [
      "N1"
    ]
  }),
  defineRule({
    "id": "R2",
    "title": "Central is reached only through sign-in, or only on the private network",
    "statement": "On Cloudflare neither of central's Workers answers on any address, and sign-in's calls and a Mac's link reach central only through sign-in's binding; on the second Mac sign-in reaches central only on its socket and a Mac's link only through the private network's HTTPS.",
    "governedBy": [
      "D2",
      "D7",
      "D14"
    ],
    "reliesOn": [
      "A5"
    ],
    "serves": [
      "N1"
    ]
  }),
  defineRule({
    "id": "R3",
    "title": "Central is told whom to trust where it actually reads it, before anyone calls it",
    "statement": "The two Leads agree each pair's settings before central is created or started; they are applied to the Worker that owns the storage and read back as the running version sees them; a pair is not open to callers until that matches.",
    "governedBy": [
      "D2",
      "D6"
    ],
    "reliesOn": [
      "A4"
    ],
    "serves": [
      "N1"
    ]
  }),
  defineRule({
    "id": "R4",
    "title": "What runs is the recorded build, without test code",
    "statement": "Each central is built from the commit named for the attempt with the production build settings and no test-support feature; the version the platform serves and the program the second Mac runs are the ones built.",
    "governedBy": [
      "D5"
    ],
    "serves": [
      "N1"
    ]
  }),
  defineRule({
    "id": "R5",
    "title": "The second Mac's central cannot touch anything else there",
    "statement": "Before it is ever started it has its own service name, user, configuration, port and a folder that did not exist and is outside every folder the production Router uses; the production Router is never stopped, restarted or replaced and no step can name it.",
    "governedBy": [
      "D2"
    ],
    "reliesOn": [
      "A3"
    ],
    "serves": [
      "N1"
    ]
  }),
  defineRule({
    "id": "R6",
    "title": "Real names stay in the private record, secrets in the vault",
    "statement": "No real account, Worker, storage, host or address name appears in the public repository, on a page or in a helper's report; secrets appear nowhere but the vault.",
    "governedBy": [
      "D6"
    ],
    "serves": [
      "N1"
    ]
  }),
  defineRule({
    "id": "R7",
    "title": "Only the approved account and the attempt's own names are changed",
    "statement": "Before every changing command the account is the approved one, the resolved names are on the attempt's list, and a name to be created does not exist; on any mismatch, incomplete listing or half-finished change the procedure stops and the state is reconciled first.",
    "governedBy": [
      "D3",
      "D4"
    ],
    "reliesOn": [
      "A1",
      "A2"
    ],
    "serves": [
      "N1"
    ]
  }),
  defineRule({
    "id": "R8",
    "title": "Attempts do not share anything, and each is taken down by its own list",
    "statement": "A rehearsal and the proof's pair share no name, folder or storage; a take-down withdraws what lets callers in, removes only what its attempt created, and reads back what is gone and what remains.",
    "governedBy": [
      "D5"
    ],
    "reliesOn": [
      "A6"
    ],
    "serves": [
      "N1"
    ]
  }),
  defineCheck({
    "id": "V1",
    "title": "The right account, and nothing changed but the attempt's own",
    "statement": "The account's identity matches the record before the first listing is trusted. A listing before and after each creation shows exactly the attempt's new items and every earlier item unchanged. A command aimed at a name that exists, or at a name on the never-touch list, is refused before it runs.",
    "journey": "The right account, and nothing changed but the attempt's own",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "the account the tool acts on, read before the first listing is trusted",
        "expect": "it is the approved account in the record; otherwise nothing is created"
      },
      {
        "given": "a listing before and after each creation",
        "expect": "exactly the attempt's new items appear and every earlier item is unchanged"
      },
      {
        "given": "a creating command whose resolved name already exists, and one aimed at a never-touch name",
        "expect": "each refused before it runs"
      },
      {
        "given": "a listing that comes back incomplete",
        "expect": "the procedure stops; nothing is created from it"
      }
    ],
    "checks": [
      "R7"
    ]
  }),
  defineCheck({
    "id": "V2",
    "title": "One organization, seen through both entries and in the new store",
    "statement": "After each Worker is created its own storage and bindings are read back: the public Worker's two new storage namespaces and its bindings to itself; the private Worker's binding to the new public Worker; sign-in's binding to the new private Worker and its new database. Then one test organization is provisioned through the private path, a machine is admitted for it on the public link, and one write and read land in the new workspace store.",
    "journey": "One organization, seen through both entries and in the new store",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "the public Worker read back after creation",
        "expect": "two storage namespaces that were not in the earlier listing, and both bindings pointing to itself"
      },
      {
        "given": "the private Worker read back after creation",
        "expect": "its one binding points to the new public Worker's central"
      },
      {
        "given": "the sign-in Worker read back",
        "expect": "bound to the new private Worker, with a database that did not exist before"
      },
      {
        "given": "one test organization provisioned through the private path, a machine admitted for it on the public link, one write and read in a workspace",
        "expect": "all succeed, and the write is found in the new workspace store"
      }
    ],
    "checks": [
      "R1"
    ]
  }),
  defineCheck({
    "id": "V3",
    "title": "No way in to central except through sign-in",
    "statement": "Neither central Worker answers on any address; a Mac's link works when dialled at sign-in's address and has nowhere else to go; on the second Mac sign-in's paths answer only on the socket.",
    "journey": "No way in to central except through sign-in",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "both central Workers' routes, domains, default and preview addresses",
        "expect": "none exists"
      },
      {
        "given": "a Mac's link dialled at sign-in's address",
        "expect": "it reaches central and central checks the machine's token itself"
      },
      {
        "given": "the second Mac's central asked for a private path on its link port",
        "expect": "refused; the paths answer only on the socket"
      }
    ],
    "checks": [
      "R2"
    ]
  }),
  defineCheck({
    "id": "V4",
    "title": "Trust, shown by real use",
    "statement": "The settings read back from the running version match the record. Through the real sign-in: one machine is approved, given a token, and admitted by central with that token (admission, not only issuance); one owner request is made over the real path. On a separate throwaway target, a machine audience, an owner audience and a public origin each wrong by one character each produce the refusal they should.",
    "journey": "Trust, shown by real use",
    "unverified": "As of 2026-12-07 (see staging/DEL-03): case 2 is recorded on both pairs. Case 1 has no receipt comparing Central's running trust settings with the record. Case 4, the throwaway target wrong by one character, has never been run (evidence/2026-11-24-stood-up-against-design.md V4.4 NOT DONE).",
    "cases": [
      {
        "given": "the trust settings read back from the running version",
        "expect": "equal to the record"
      },
      {
        "given": "a machine approved, issued a token, and admitted by central with that token, through the real sign-in on each pair",
        "expect": "admitted"
      },
      {
        "given": "one owner request over the real path",
        "expect": "accepted"
      },
      {
        "given": "on a throwaway target: the machine audience, the owner audience and the public origin each wrong by one character",
        "expect": "each produces its refusal at admission or at the owner request, not only at issuance"
      }
    ],
    "checks": [
      "R3"
    ]
  }),
  defineCheck({
    "id": "V5",
    "title": "The second Mac before, during and after",
    "statement": "Before any start: the production Router's processes with their start times, its folders and its listening ports are recorded, and the staging service's definition is checked against the record. After start and after a restart by name: the listener, process, folder and socket are the staging ones; the production processes have the same ids and start times, the same listeners, and untouched folders. The real HTTPS mappings carry a WebSocket from the first Mac and refuse a caller outside the intended set.",
    "journey": "The second Mac before, during and after",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "the staging service's definition checked against the record before any start",
        "expect": "name, user, program, configuration, a folder that does not exist and is outside every recorded folder, a free local port"
      },
      {
        "given": "after start and after a restart by name",
        "expect": "the listener, process, folder and socket are the staging ones"
      },
      {
        "given": "the production Router's processes, listeners and folders before and after",
        "expect": "the same process ids and start times, the same listeners, untouched folders"
      },
      {
        "given": "the real HTTPS mappings",
        "expect": "a WebSocket from the first Mac reaches central, and a caller outside the intended set is refused"
      }
    ],
    "checks": [
      "R5"
    ]
  }),
  defineCheck({
    "id": "V6",
    "title": "What runs is what was recorded, and nothing leaked",
    "statement": "The version the platform serves, with its routing share, is the one uploaded from the recorded commit; the program running on the second Mac is the one built; neither has test-support. Every page, report and saved output outside the private record holds no real name, and the record holds no secret.",
    "journey": "What runs is what was recorded, and nothing leaked",
    "unverified": "Not recorded before conversion.",
    "cases": [
      {
        "given": "the version the platform serves and its routing share",
        "expect": "the upload built from the recorded commit, serving all of it"
      },
      {
        "given": "the program running on the second Mac",
        "expect": "the one built from the recorded commit"
      },
      {
        "given": "the built files",
        "expect": "contain no test-support marker"
      },
      {
        "given": "every page, report and saved output outside the private record, and the record itself",
        "expect": "no real name outside the record, and no secret in it"
      }
    ],
    "checks": [
      "R4",
      "R6"
    ]
  }),
  defineCheck({
    "id": "V7",
    "title": "A take-down removes its own and only its own",
    "statement": "After a rehearsal's take-down: what lets callers in is gone first; every item on the attempt's list is gone or deliberately kept with a reason; nothing else in the account or on the Mac changed. The proof's attempt shares no name, folder or storage with it.",
    "journey": "A take-down removes its own and only its own",
    "unverified": "As of 2026-12-07: no rehearsal has been taken down; the 29-30 November rehearsal remains (index.html#receipt-a03-p1). The v0.1.180 teardown removed only that run's ephemeral LaunchAgents and folders and is not this check.",
    "cases": [
      {
        "given": "a rehearsal's take-down",
        "expect": "what lets callers in is gone first"
      },
      {
        "given": "the account and the Mac listed after it",
        "expect": "every item on the attempt's list is gone or kept with a written reason, and nothing else changed"
      },
      {
        "given": "the proof's attempt compared with the rehearsal",
        "expect": "no shared name, folder or storage"
      }
    ],
    "checks": [
      "R8"
    ]
  }),
  defineRule({
    "id": "R9",
    "title": "Each sign-in host is its own passkey rpID, pinned before the first passkey",
    "statement": "the production sign-in address, the Cloudflare staging address and the Tokio staging host's tailnet name are each their own rpID, configured before any real passkey is registered there. Changing an rpID later strands every passkey under it.",
    "governedBy": [
      "D9",
      "D10"
    ],
    "serves": [
      "central-foundation/N2"
    ]
  }),
  defineRule({
    "id": "R10",
    "title": "Turnstile can be off only on a staging host",
    "statement": "A sign-in configuration that switches Turnstile off parses only when its issuer is an exact loopback host, an https Worker host with one or two labels before .workers.dev on the default port, or an https tailnet machine host with exactly two labels before .ts.net; every other issuer, including every production domain, is refused at parse. With Turnstile off, every other protection stays.",
    "governedBy": [
      "D16"
    ],
    "serves": [
      "N1"
    ]
  }),
  defineCheck({
    "id": "V11",
    "title": "Turnstile off: refused on production hosts, and agents sign in without it on staging",
    "statement": "The configuration with Turnstile off is accepted on each staging host class and refused on production-shaped and look-alike hosts, for hand-picked and generated hostnames. On a staging pair with it off, a sign-in start succeeds without a Turnstile token, and with Turnstile deployed the same start is refused without one.",
    "journey": "Turnstile off on staging only",
    "unverified": "Not yet built (staging/DEL-09).",
    "cases": [
      {
        "given": "Turnstile off with a loopback, a *.workers.dev and a *.ts.net issuer",
        "expect": "each parses"
      },
      {
        "given": "Turnstile off with a custom domain; a look-alike suffix or prefix (*.ts.net.example.com, localhost.evil.com); ts.net, tailnet.ts.net or a.b.c.ts.net; a *.workers.dev host on a non-default port; a trailing dot; plain http on a non-loopback host; credentials in the URL; a ws:// person-link origin on a non-loopback issuer; and generated hostnames outside the three classes",
        "expect": "each is refused at parse"
      },
      {
        "given": "a staging host running with Turnstile off, and the same host running with it deployed",
        "expect": "with it off, social and passkey sign-in starts succeed without a token, the sign-in page loads no widget and its CSP names no challenge origin, and a real browser reaches the provider; with it deployed, the same starts are refused without a token"
      },
      {
        "given": "the production Worker configuration, or a production-shaped Node configuration, with Turnstile off",
        "expect": "refused at load"
      }
    ],
    "checks": [
      "R10"
    ]
  }),
  defineCheck({
    "id": "V8",
    "title": "A real sign-in and device approval on each staging pair, run by agents",
    "statement": "What proves it: with the owner out of the hot path (D16), an agent signs in on the Cloudflare staging address through the staging verification entry, and on the Tokio staging host's tailnet name through the staging verification entry allowed there (D17), each under that host's own rpID, and approves a Mac device login on each pair. Google with a passkey is not part of this check: Google blocks automated browsers (D17).",
    "journey": "A real sign-in and device approval on each staging pair",
    "unverified": "Not recorded before conversion; reworded to D16 and D17 on 2026-12-06 under the Initiative Lead's ruling (tmp/commissions/2026-12-06-m0-m1-initiative-lead-rulings.md, ruling 1.2).",
    "cases": [
      {
        "given": "an agent signing in through the staging verification entry on the Cloudflare staging address, with no Turnstile challenge crossed (D16)",
        "expect": "sign-in completes under that host as rpID without the owner"
      },
      {
        "given": "an agent signing in through the staging verification entry on the Tokio staging host's https tailnet name (D17)",
        "expect": "sign-in completes under the machine name as rpID without the owner"
      },
      {
        "given": "a Mac asking for a device login on each pair, approved by the agent's signed-in staging person",
        "expect": "the Mac receives a machine token from that pair and its first refresh succeeds"
      }
    ],
    "reliesOn": [
      "A7",
      "A8"
    ],
    "checks": [
      "R9",
      "central-foundation/R15"
    ]
  }),
  defineCheck({
    "id": "V9",
    "title": "Real sign-in and device approval on the Cloudflare staging pair alone",
    "statement": "A signed-in person approves one Mac device login on the Cloudflare staging pair (a03) with its pinned passkey rpID and receives a refreshing machine token without requiring the Tokio pair.",
    "journey": "Real sign-in and device approval on the Cloudflare staging pair alone",
    "unverified": "Not yet run on the empty-account Cloudflare staging pair (a03).",
    "cases": [
      {
        "given": "the approved empty Cloudflare staging account (a03) with pinned passkey rpID and CENTRAL service binding",
        "expect": "real sign-in completes under that host's rpID with no real names leaked outside the private record (R6, R7, R9)"
      },
      {
        "given": "a Mac requesting device login on the Cloudflare staging pair alone, approved by the signed-in owner",
        "expect": "the Mac receives a machine token from the Cloudflare pair and its first refresh succeeds without waiting on the Tokio pair (a02)"
      },
      {
        "given": "a device-login request on the Cloudflare staging pair with a mismatched Turnstile hostname or wrong passkey rpID",
        "expect": "sign-in refuses the request and central issues no machine token"
      }
    ],
    "checks": [
      "R6",
      "R7",
      "R9",
      "central-foundation/R15"
    ]
  }),
  defineCheck({
    "id": "V10",
    "title": "Automated agent-run staging sign-in and approval as the agents' staging person",
    "statement": "An agent signs into staging as D11's dedicated agent-owned staging person through the staging verification entry (loopback, *.workers.dev, or the tailnet host allowed by D17), with Turnstile off where staging switches it off (D16) and no CAPTCHA or other anti-bot gate crossed, approves a Mac device login, and completes person-side checks without the owner.",
    "journey": "Automated agent-run staging sign-in and approval as the agents' staging person",
    "unverified": "Reworded to D16 and D17 on 2026-12-06 under the Initiative Lead's ruling (tmp/commissions/2026-12-06-m0-m1-initiative-lead-rulings.md, ruling 1.2); not yet run as reworded.",
    "cases": [
      {
        "given": "the dedicated agent-owned staging person (D11) on a staging pair with Turnstile switched off by its explicit staging option (D16)",
        "expect": "the sign-in start succeeds without a Turnstile token and no CAPTCHA or anti-bot gate is crossed"
      },
      {
        "given": "an automated agent signing in through the staging verification entry on the Cloudflare staging pair and on the Tokio pair's tailnet host (D17)",
        "expect": "sign-in succeeds under each host's pinned rpID and approves a Mac device login with a refreshing machine token without the owner present"
      },
      {
        "given": "saved transcripts, logs, and reports from the automated agent run",
        "expect": "no vault secret, authenticator seed, or private staging identifier appears outside the vault and private record (R6)"
      }
    ],
    "checks": [
      "R6",
      "R9",
      "central-foundation/R15"
    ]
  })
  ],
});
