import { defineRuling } from './design-sdk.generated.ts';

export default [
  defineRuling({
    "id": "D17",
    "title": "News after the first outcome changes the record only",
    "sources": [
      {
        "href": "index.html#D17",
        "excerpt": "A · The record only (recommended)"
      }
    ],
    "statement": "A receipt that arrives after the sender was told the first outcome updates central's record. Central queues no second outcome to the sender.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "index.html#D17",
        "excerpt": "A · The record only (recommended)"
      }
    }
  }),
  defineRuling({
    "id": "D18",
    "title": "There is no sender cancel",
    "sources": [
      {
        "href": "../2026-11-messages/index.html#D4",
        "excerpt": "tehres no cancelling planend at allf",
        "verbatim": true
      }
    ],
    "statement": "A sender cannot cancel a message, and no cancel is designed.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "../2026-11-messages/index.html#D4",
        "excerpt": "tehres no cancelling planend at allf",
        "verbatim": true
      }
    }
  }),
  defineRuling({
    "id": "D1",
    "title": "Types in the client, logic in the server",
    "sources": [
      {
        "href": "index.html#D1",
        "excerpt": "its literally sharing types in client and putting logic in server",
        "verbatim": true
      }
    ],
    "statement": "Central is a typed client and a service. Shared types live with the client. Logic lives in the service that owns the data, which reaches storage only through its repository. SQL never crosses from one object to another.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "index.html#D1",
        "excerpt": "its literally sharing types in client and putting logic in server",
        "verbatim": true
      }
    }
  }),
  defineRuling({
    "id": "D2",
    "title": "The alarm reads unfinished rows through partial indexes",
    "sources": [
      {
        "href": "index.html#D2",
        "excerpt": "awesome lets do that"
      }
    ],
    "statement": "Each job exposes its next due time as a view over its own table. Partial indexes cover only unfinished rows. One short checked statement in the engine reads the views. Nothing new is stored.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "index.html#D2",
        "excerpt": "awesome lets do that"
      }
    }
  }),
  // weight: design
  defineRuling({
    "id": "D3",
    "title": "Five lines every central unit must meet before it merges",
    "sources": [
      {
        "href": "index.html#D3",
        "excerpt": "The five-line gate"
      }
    ],
    "statement": "A unit merges only when: every query is checked at compile time; each lifecycle is a state machine that is the only writer, with generated tests; each reply admits only what the service can produce; hosts hold no logic; nothing of the replaced path is left.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "It turns the owner's bar for central (compile-time safety, explicit state machines with generated tests, no logic in hosts, no leftovers) into five things a reviewer can mark met or not met with a file and line.",
      "decidedOn": "2026-11-20",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D4",
    "title": "Sign-in trust and machine login are two units on a fresh database",
    "sources": [
      {
        "href": "index.html#D4",
        "excerpt": "The ruling on the cut"
      }
    ],
    "statement": "The sign-in work lands as two pull requests: trust and the organization stamp first, then machine login. Neither migrates data from the old central.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "Trust and the stamp can be proven against main's behaviour alone. Machine login cannot merge until sign-in's reader accepts every change record central writes. Splitting lets the first land now. Staging starts empty, so nothing is carried over.",
      "decidedOn": "2026-11-21",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D5",
    "title": "The link closes with a typed code both sides share",
    "sources": [
      {
        "href": "index.html#D5",
        "excerpt": "machine authority revoked"
      }
    ],
    "statement": "When central closes a link for a reason the Mac must act on, the close carries a code from one shared type. Neither side matches on text. The values are Revoked, Expired and Inactive. The Mac renews and dials again on Expired, stops dialling on Revoked or Inactive until a new grant, and treats a close with no code as a lost connection.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "On main one close site says 'machine authority revoked' and nine say 'machine authority expired or revoked'; the Mac matches the longer text exactly and would redial a revoked machine. Agreed with the Mac Lead on 21 November.",
      "decidedOn": "2026-11-21",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D6",
    "title": "The unused client-disable messages are removed",
    "sources": [
      {
        "href": "index.html#D6",
        "excerpt": "DROP them"
      }
    ],
    "statement": "DisableMachineClient and DisabledMachineClient leave central's identity contract with their schemas and tests. Disabling downstream clients on revoke stays owed and undesigned.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "Nothing in sign-in, on the Mac or on the link uses them; the Sign-in Lead and the Mac Lead each confirmed their side on 21 November. A type without a consumer is design nobody asked for.",
      "decidedOn": "2026-11-21",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D7",
    "title": "One allowance change record, with named fields",
    "sources": [
      {
        "href": "index.html#D7",
        "excerpt": "machineAllowanceChanged"
      }
    ],
    "statement": "The change-record page is one list discriminated by kind. The six other existing kinds keep the flat shape {id, requestId, kind, origin, targetId, createdAtMillis}. The kind allowanceChanged is replaced by machineAllowanceChanged: {id, requestId, kind, origin, machineId, workspaceId, state: 'active' | 'withdrawn', createdAtMillis}, with no targetId. Expiry-driven withdrawal has origin automatic. Order, cursor and paging do not change. Central emits it only after sign-in's reader accepts it.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "Sign-in only displays change records and keys on no field; it has no stored allowanceChanged rows. Staging starts empty and production stays on the old central, so no database has to keep the old kind readable. One kind with named fields lets both sides' types reject a wrong combination. Agreed with the Sign-in Lead on 21 November.",
      "decidedOn": "2026-11-21",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D9",
    "title": "Sign-in lists workspaces through one more owner route, with the look-up's row",
    "sources": [
      {
        "href": "index.html#D9",
        "excerpt": "returns the look-up's own row for every workspace"
      }
    ],
    "statement": "A ninth owner route on sign-in's private wire takes nothing beyond the organization its request is scoped to, needs the workspace look-up's permission, and returns the look-up's row for every workspace; sign-in shows the active ones.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "Sign-in's approval picker needs the list and central has no route for it; reusing the look-up's row keeps one shape for a workspace on this wire.",
      "decidedOn": "2026-11-21",
      "sourceKind": "author"
    }
  }),
  defineRuling({
    "id": "D10",
    "title": "How central finds what is due without reading everything pending",
    "sources": [
      {
        "href": "index.html#D10",
        "excerpt": "D10"
      }
    ],
    "statement": "C: one table of due times owned by the engine, with one writer, and a check that compares it with the computed view. Selected by the owner in his review of 22 November, relayed by the Mac Lead.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-22",
      "source": {
        "href": "index.html#D10",
        "excerpt": "D10"
      }
    }
  }),
  defineRuling({
    "id": "D12",
    "title": "Generated types are for the internal calls between central and the authentication system, and nothing else",
    "sources": [
      {
        "href": "index.html#D12",
        "excerpt": "for any call scentral has to make to authenticaiton system we use specta with zod o nly this only form central to auttaicaiton for any reqeusts or infordamtion it needs taht sit",
        "verbatim": true
      }
    ],
    "supersedes": "central-path/D8",
    "statement": "Specta with Zod generates TypeScript types only for the calls between central and the authentication system, in both directions, on their internal private link. No generated TypeScript exists for anything a person does.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-24",
      "source": {
        "href": "index.html#D12",
        "excerpt": "for any call scentral has to make to authenticaiton system we use specta with zod o nly this only form central to auttaicaiton for any reqeusts or infordamtion it needs taht sit",
        "verbatim": true
      }
    }
  }),
  defineRuling({
    "id": "D14",
    "title": "The Tokio pair runs on the private network, paired by host",
    "sources": [
      {
        "href": "index.html#D14",
        "excerpt": "do we not have tailscale for local entwork?  we ahve to assume private network le tme knwo if im off?"
      }
    ],
    "statement": "The self-hosted pair is sign-in's Node host and central on Tokio, on one machine in the owner's tailnet. Sign-in reaches central only over central's private Unix socket. The Macs and the owner's browser reach the Node host over Tailscale, and there is no public tunnel.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "index.html#D14",
        "excerpt": "do we not have tailscale for local entwork?  we ahve to assume private network le tme knwo if im off?"
      }
    }
  }),
  defineRuling({
    "id": "D15",
    "title": "Organizations are silos: no server-side machine claim",
    "sources": [
      {
        "href": "index.html#D15",
        "excerpt": "you get rid of the mahcine then reregister.  orgnization are silos"
      }
    ],
    "statement": "A machine belongs to one organization at a time. To move it, the person removes it and registers it again. Nothing on the server coordinates organizations; the Router refuses to register while it is already registered.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-20",
      "source": {
        "href": "index.html#D15",
        "excerpt": "you get rid of the mahcine then reregister.  orgnization are silos"
      }
    }
  }),
  defineRuling({
    "id": "D13",
    "title": "Machine allowances live in their own table",
    "sources": [
      {
        "href": "index.html#D13",
        "excerpt": "we want allwoance talbes"
      }
    ],
    "statement": "Which workspaces a machine may use is a table with one row per machine and workspace, not a JSON column on the machine.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-20",
      "source": {
        "href": "index.html#D13",
        "excerpt": "we want allwoance talbes"
      }
    }
  }),
  // weight: design
  defineRuling({
    "id": "D16",
    "title": "A repeated approval with changed bound fields is a conflict",
    "sources": [
      {
        "href": "index.html#D16",
        "excerpt": "1 · Approval replay"
      }
    ],
    "statement": "For the same request ID and machine, equal bound fields (machine, label, workspaces as a set, code expiry, approver) return the first answer with no write. Otherwise central answers DeviceLoginRefusal::RequestConflict {}, with no write. The approver's factor time is not bound.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "sign-in-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "The Sign-in Lead owns what machine-login approvals mean. Main today silently returns the first snapshot even when the label or workspaces changed. The central Lead confirmed this rule in the C3 cut on 21 November.",
      "decidedOn": "2026-11-20",
      "sourceKind": "author"
    }
  }),
];
