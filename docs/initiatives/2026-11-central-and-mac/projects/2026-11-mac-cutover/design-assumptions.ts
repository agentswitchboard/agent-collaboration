import { defineAssumption } from './design-sdk.generated.ts';

export default [
  // weight: design
  // by: mac-lead lead
  // settledBy: owner
  defineAssumption({
    "id": "A1",
    "title": "Start-up on a Mac means the owner logging in",
    "sources": [
      {
        "href": "index.html#A1",
        "excerpt": "yes to now, i do want mac to come unattended can be later."
      }
    ],
    "statement": "The programs are registered for the logged-in user and come up at login. Running before anyone logs in is not promised in this work, because the Keychain items the programs read belong to the login session. It is wanted later.",
    "status": "confirmed",
    "by": {
      "alias": "mac-lead",
      "role": "lead"
    },
    "weight": "design",
    "settledBy": "owner",
    "resolution": {
      "href": "index.html#A1",
      "excerpt": "yes to now, i do want mac to come unattended can be later."
    }
  }),
  // weight: design
  // by: mac-lead lead
  // settledBy: mac-lead
  defineAssumption({
    "id": "A2",
    "title": "The same as the CLI removes no existing check",
    "sources": [
      {
        "href": "index.html#A2",
        "excerpt": "the door identifies no caller"
      }
    ],
    "statement": "Letting the daemon stand where the CLI stands removes no check, because the interface identifies no caller. Read from source at main: a call is admitted by reaching the socket or the loopback address, then checked for shape, target and operation id. The actor in a request is a claim the Router does not verify.",
    "status": "confirmed",
    "by": {
      "alias": "mac-lead",
      "role": "lead"
    },
    "weight": "design",
    "settledBy": "mac-lead",
    "resolution": {
      "href": "index.html#A2",
      "excerpt": "the door identifies no caller"
    }
  }),
  // weight: design
  // by: mac-lead lead
  // settledBy: owner
  defineAssumption({
    "id": "A7",
    "title": "Superseded for M2 Goal #1 by initiative/D113: Hop 1 per-session MCP proof + Central-authenticated intake ship before prod cutover",
    "sources": [
      {
        "href": "index.html#A7",
        "excerpt": "i want tokesn i think auth is improtant for agents"
      }
    ],
    "statement": "Closed/superseded by owner ruling initiative/D113 (2026-12-04): caller identity is no longer parked past cutover. Before prod Central cutover and Homebrew v0.1.180, M2 Goal #1 requires Hop 1 per-session MCP Bearer/stdio proof on the Mac, Hop 2 Central secret_hash verification, Central-authenticated create_admitted() start intake, and 100% Central Approvals (zero local-socket bypass), with encrypted session secrets stored strictly in dedicated chmod 0600 credentials.sqlite (initiative/D110). Historical text: Today any program on this Mac that can reach the interface can name any actor; the owner originally parked session secrets as a future feature.",
    "status": "refuted",
    "by": {
      "alias": "mac-lead",
      "role": "lead"
    },
    "weight": "design",
    "settledBy": "owner",
    "resolution": {
      "href": "../../decisions.html#D113-source",
      "excerpt": "i need wakes frsit. then i need create sesions"
    }
  }),
  // weight: design
  // by: mac-lead lead
  // settledBy: owner
  defineAssumption({
    "id": "A8",
    "title": "The Mac's session address keeps three parts and old values stay readable",
    "sources": [
      {
        "href": "index.html#A8",
        "excerpt": "five address types, the three-part form kept"
      }
    ],
    "statement": "The first design of DEL-09 assumed the Mac keeps a three-part session address (Router id, endpoint name, session id) in five types, and that every value accepted today must still parse.",
    "status": "refuted",
    "by": {
      "alias": "mac-lead",
      "role": "lead"
    },
    "weight": "design",
    "settledBy": "owner",
    "resolution": {
      "href": "../2026-11-mac-side/decision-session-name.html#sessions/D28",
      "excerpt": "I'm fine with not migrating history"
    }
  }),
];
