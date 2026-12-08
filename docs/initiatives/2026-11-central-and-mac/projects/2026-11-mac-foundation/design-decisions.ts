import { defineRuling } from './design-sdk.generated.ts';

export default [
  defineRuling({
    "id": "D16",
    "title": "collaboration-runtime is taken apart",
    "sources": [
      {
        "href": "index.html#D16",
        "excerpt": "reuntiem cannot be agod crate"
      }
    ],
    "statement": "The crate collaboration-runtime ceases to exist and each surviving job is in a crate named for that job.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "index.html#D16",
        "excerpt": "reuntiem cannot be agod crate"
      }
    }
  }),
  // weight: design
  defineRuling({
    "id": "D23",
    "title": "No crate of state machines; each machine moves with the code that drives it",
    "sources": [
      {
        "href": "index.html#D23",
        "excerpt": "That crate is withdrawn"
      }
    ],
    "statement": "The crate switchboard-harness-rules is withdrawn. A state machine moves only together with the code that drives it. That the deciding code does no input or output is then not refused by the build on its own, and DEL-06 says how it is held.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "mac-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "The owner said on 21 November that the actual state machines live in the service or crate related to their logic, not in a crate for machines. The program design named a crate, switchboard-harness-rules, to hold all ten, which contradicts that.",
      "decidedOn": "2026-11-21",
      "sourceKind": "contract",
      "source": {
        "href": "index.html#D23",
        "excerpt": "That crate is withdrawn"
      }
    }
  }),
  defineRuling({
    "id": "D24",
    "title": "The Router interfaces with Phase 2 at the interface, as a priority",
    "sources": [
      {
        "href": "index.html#D24",
        "excerpt": "we need to interface with phase 2"
      }
    ],
    "statement": "The Router gives Phase 2 the interface it is building against, at the interface, as a priority. The owner confirmed this reading of his words; it is not a choice of where the provider interface sits.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "index.html#D24",
        "excerpt": "we need to interface with phase 2"
      }
    }
  }),
  defineRuling({
    "id": "D25",
    "title": "The daemon needs only types; types are cleanly separated, in crates of their own, and fit payload-or-stream calls with a state machine for the transitions",
    "sources": [
      {
        "href": "index.html#D25",
        "excerpt": "good segregated types that would work with an actual TUI"
      }
    ],
    "statement": "The AgentStudio daemon needs only types from the Router. The types that cross the interface are cleanly separated, in crates of their own, and fit calls that return either one payload or a stream. The transitions of a stream are held by a state machine.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "index.html#D25",
        "excerpt": "good segregated types that would work with an actual TUI"
      }
    }
  }),
];
