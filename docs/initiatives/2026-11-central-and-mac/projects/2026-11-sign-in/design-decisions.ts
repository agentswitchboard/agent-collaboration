import { defineRuling, defineChoice } from './design-sdk.generated.ts';

export default [
  defineRuling({
    "id": "D7",
    "title": "Approval answers need no fresh second factor",
    "sources": [
      {
        "href": "index.html#D7",
        "excerpt": "None beyond being signed in"
      }
    ],
    "statement": "Answering any approval needs only a valid sign-in with approval:decide; no step-up, and central's factorRequired reply was removed.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-23",
      "source": {
        "href": "index.html#D7",
        "excerpt": "None beyond being signed in"
      }
    }
  }),
  defineRuling({
    "id": "D8",
    "title": "Only the organization owner answers approvals until workspace membership exists",
    "sources": [
      {
        "href": "index.html#D8",
        "excerpt": "Workspace member isolation is absolutely required"
      }
    ],
    "statement": "approval:decide is granted to the owner role only; members get it only once workspace membership exists and central checks it at applying time.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-23",
      "source": {
        "href": "index.html#D8",
        "excerpt": "Workspace member isolation is absolutely required"
      }
    }
  }),
  // weight: design
  defineRuling({
    "id": "D9",
    "title": "The Me page's passkey-list read uses the ordinary rate class",
    "sources": [
      {
        "href": "index.html#D9",
        "excerpt": "spend the ceremony budget"
      }
    ],
    "statement": "GET /api/auth/passkey/list-user-passkeys moves from callback-passkey (10 a minute per address, shared with passkey ceremonies) to other; ceremonies and writes stay strict.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "sign-in-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "Under the owner's direction to be resilient and not hurt users, a session-gated read of the person's own records must not spend the ceremony budget. Cost: reads now limited only by the ordinary class. Yours to change. Shipped in Switchboard PR #22.",
      "decidedOn": "2026-11-23",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D10",
    "title": "Passkey registration faults are classified before Better Auth's plugin runs",
    "sources": [
      {
        "href": "index.html#D10",
        "excerpt": "told apart from server faults"
      }
    ],
    "statement": "A before hook re-verifies a registration without writing; known client faults answer 400 with a closed reason, unknown verifier failures answer 500, both before the plugin consumes anything. Accepted residue: a client certificate chain with duplicate certificates answers 500.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "sign-in-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "The plugin turns every verification error into 500; F1's no-5xx rule needs client faults told apart from server faults, without patching Better Auth. Cost: verification runs twice on a valid registration, and classification is pinned to SimpleWebAuthn 13.3.3. Shipped in Switchboard PR #23.",
      "decidedOn": "2026-11-23",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D11",
    "title": "The approvals CLI selects one option or refuses",
    "sources": [
      {
        "href": "index.html#D11",
        "excerpt": "never be sent with a guessed option"
      }
    ],
    "statement": "approve takes the single allow option and deny the single decline option; --option overrides; several or none matching is refused locally with nothing sent. Questions use approvals answer --field, multi-choice as a comma list; approve and deny never answer a question.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "sign-in-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "An approval must never be sent with a guessed option. Cost: an abort option is reachable only through --option. Switchboard PR #24.",
      "decidedOn": "2026-11-23",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D12",
    "title": "A lost answer is recovered by repeating it, with nothing stored locally",
    "sources": [
      {
        "href": "index.html#D12",
        "excerpt": "Central replays only the identical answer"
      }
    ],
    "statement": "With --operation-id the CLI sends the decide at once, with no read, so a retained result is recovered even after losing approval:decide; the caller restates the whole answer (--option, the verb, or the printed --answer JSON for a question).",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "sign-in-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "Central replays only the identical answer, and a read needs the current grant. Cost: the caller must keep the printed command; nothing is kept in the Keychain. Switchboard PR #24.",
      "decidedOn": "2026-11-23",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D13",
    "title": "organization:repairWork is owner-only",
    "sources": [
      {
        "href": "index.html#D13",
        "excerpt": "one line widens it"
      }
    ],
    "statement": "The engine repair permission is granted to the owner role only; members hold neither repairWork nor readAudit.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "sign-in-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "The owner's 'owner and granted members' answer was about approvals, not repair. Cost: none today; one line widens it. Agreed with the central Lead; on the owner's page under the engine card.",
      "decidedOn": "2026-11-23",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D14",
    "title": "Central times are UTC with no fraction or exactly three digits",
    "sources": [
      {
        "href": "index.html#D14",
        "excerpt": "traced every C3 time to a millisecond value"
      }
    ],
    "statement": "Sign-in's trust boundary accepts a CentralTime only as RFC 3339 with Z and no fraction or exactly three fraction digits.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "sign-in-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "Central stores milliseconds and its builder traced every C3 time to a millisecond value; a stricter check refuses anything else. Cost: a future central change to finer times would be refused until widened.",
      "decidedOn": "2026-11-23",
      "sourceKind": "author"
    }
  }),
  defineRuling({
    "id": "D15",
    "title": "A person comes in by the same interface as a Mac",
    "sources": [
      {
        "href": "../../history/big-rocks.html#rock-2",
        "excerpt": "Your words were that a person reaches central the way a Mac does",
        "verbatim": true
      }
    ],
    "statement": "A person reaches central the way a Mac does: sign-in passes a person's connection to central's Mac-facing Worker, and that Worker accepts it.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-24",
      "source": {
        "href": "../../history/big-rocks.html#rock-2",
        "excerpt": "so the Mac-facing Worker should accept the person's connection",
        "verbatim": true
      }
    }
  }),
  defineChoice({
    "id": "D16",
    "title": "How sign-in learns a Mac was removed once revoking goes to central directly",
    "sources": [
      {
        "href": "../../history/one-way-doors.html#D9",
        "excerpt": "One-way doors"
      },
      {
        "href": "../../work-logs/2026-11-24/readings/relay-removal-map.md",
        "excerpt": "Owner decision required"
      }
    ],
    "question": "Once a person's revoke call goes to central directly, how does sign-in learn that the Mac's enrollment was ended? Until it is chosen, revoking stays on the signed relay, so the relay cannot be fully deleted.",
    "options": [
      {
        "id": "central-pushes",
        "title": "Central pushes a private enrollment-ended fact to sign-in and retries until sign-in acknowledges it"
      },
      {
        "id": "sign-in-reconciles",
        "title": "Sign-in reconciles from a private read of central's ended enrollments"
      },
      {
        "id": "next-refresh",
        "title": "Sign-in disables its record only when that Mac next tries to refresh"
      }
    ],
    "recommended": {
      "option": "central-pushes",
      "by": {
        "alias": "mac-lead",
        "role": "lead"
      }
    },
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-24",
      "source": {
        "href": "../../history/one-way-doors.html#D9",
        "excerpt": "Central tells sign-in over the private link, and keeps trying until sign-in confirms"
      },
      "chosen": "central-pushes",
      "decision": "Central tells sign-in over the private link that a Mac's enrollment ended, and keeps trying until sign-in confirms."
    }
  }),
  defineChoice({
    "id": "D17",
    "title": "Where the browser person page gets the shapes of its calls to central",
    "sources": [
      {
        "href": "../../history/one-way-doors.html#D10",
        "excerpt": "One-way doors"
      },
      {
        "href": "../../work-logs/2026-11-24/readings/relay-removal-map.md",
        "excerpt": "Owner decision required"
      }
    ],
    "question": "Where does the browser person page in sign-in get the shapes of the calls it sends to central over the websocket? Until it is chosen, the browser person client is not started.",
    "options": [
      {
        "id": "hand-written-shapes",
        "title": "A few hand-written shapes for the calls it makes, checked against real central in a test"
      },
      {
        "id": "reduced-generator",
        "title": "A reduced generator for the page only"
      },
      {
        "id": "central-serves-page",
        "title": "The page moves out of sign-in and central serves it"
      },
      {"id": "generated-from-rust-with-specta", "title": "Generated from central's Rust types with Specta"}
    ],
    "recommended": {
      "option": "hand-written-shapes",
      "by": {
        "alias": "mac-lead",
        "role": "lead"
      }
    },
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-24",
      "source": {
        "href": "../../history/one-way-doors.html#D10",
        "excerpt": "Where the browser page gets the shapes of its calls to central"
      },
      "chosen": "generated-from-rust-with-specta",
      "decision": "The browser person page's types for its calls to central are generated from central's Rust types with Specta."
    }
  }),
  defineRuling({
    "id": "D18",
    "title": "The Rust person tool keeps its own login",
    "sources": [
      {
        "href": "../../history/one-way-doors.html#mine",
        "excerpt": "keeps its own sign-in and its own saved login"
      }
    ],
    "statement": "The Rust command-line tool for a person keeps its own Keychain item and its own central login command, and never opens, rotates or deletes the Node tool's item; when a refresh was sent and no validated answer was saved, it records that the saved credential may be spent and asks the person to sign in again.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "mac-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "With no shared item there is no cross-tool guard to build, and retrying a possibly spent credential could leave it unusable; whether sign-in should accept a replayed refresh is the renewal decision already before the owner.",
      "decidedOn": "2026-11-24",
      "sourceKind": "author"
    }
  })
] as const;
