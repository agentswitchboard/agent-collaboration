import { defineAssumption } from './design-sdk.generated.ts';

export default [
  // weight: design
  // by: mac-lead lead
  // settledBy: mac-lead
  // Restated on 26 November 2026. As first written (central-lead, 22 November) it described sign-in's owner CLI on a
  // signed route with a second-factor step-up; the owner replaced that design on 23 and 24 November (project D31,
  // initiative D16 and D17). The first wording stays on the page under its date.
  defineAssumption({
    "id": "A1",
    "title": "A signed-in owner can hold what an answer needs, from the command line",
    "sources": [
      {
        "href": "index.html#A1",
        "excerpt": "A person answers on their own websocket to central, holding the permission"
      }
    ],
    "statement": "A person answers on their own websocket to central, holding the permission approval:decide, with no second factor. Three things carry that and all three are merged: sign-in has the permission and gives it to the organization's owner only; central admits a person for approvals only with it; and the Router's command line has its own login, kept in the Keychain, and sends list, read and decide over the person's link.",
    "status": "confirmed",
    "by": {
      "alias": "mac-lead",
      "role": "lead"
    },
    "weight": "design",
    "settledBy": "mac-lead, from the merged code of both repositories read at the line on 26 November 2026 (Router main 30b864735, sign-in main 96ec8f4); the journey on staging is check V7's to show and has not been run",
    "resolution": {
      "href": "evidence/2026-11-26-a1-source-reading.md",
      "excerpt": "So A1 is confirmed as a statement about what the merged code provides."
    }
  }),
  // weight: design
  // by: central-lead lead
  // settledBy: central-lead
  defineAssumption({
    "id": "A2",
    "title": "Central has sessions with secrets, and delegates with parents",
    "sources": [
      {
        "href": "index.html#A2",
        "excerpt": "From the sessions design, which is passed and not"
      }
    ],
    "statement": "From the sessions design, which is passed and not built. Until it is, no session can answer or pass on, and no delegate's request can be routed.",
    "status": "confirmed",
    "by": {
      "alias": "central-lead",
      "role": "lead"
    },
    "weight": "design",
    "settledBy": "central-lead",
    "resolution": {
      "href": "index.html#DEL-06",
      "excerpt": "Built in pull request 393"
    }
  }),
  // weight: design
  // by: mac-lead lead
  // settles: Check V11 passing on DEL-12's candidate.
  // Restated on 26 November 2026 and moved from rules R7, R12 and R17 to rule R44. As first written it was settled
  // "in the source review called for by DEL-01" by reading DEL-12's implementation, while DEL-12 is blocked by
  // DEL-01: neither could be accepted first. The parked call, its fourth part, is now A5.
  defineAssumption({
    "id": "A3",
    "title": "The Mac's approval core owns one waiting request end to end",
    "sources": [
      {
        "href": "index.html#A3",
        "excerpt": "For an agent's approval or question, the Mac's approval core owns one waiting request end to end"
      }
    ],
    "statement": "For an agent's approval or question, the Mac's approval core owns one waiting request end to end: one guarded step where a wait that ended on the Mac and a reply to the agent cannot cross; a request bound to the exact thing that can use the answer, so a reused agent request number cannot receive it; and a Router run registered on the link, with its owed stops kept across a reconnect. None of these existed when the design was written. Two of the core's six pieces of work are built; the rest is not.",
    "status": "open",
    "by": {
      "alias": "mac-lead",
      "role": "lead"
    },
    "weight": "design",
    "settles": "Check V11 passing on DEL-12's candidate: its cases show the guarded step on the real harness paths, the binding under a reused agent request number, and the registered run with its owed stop across reconnects."
  }),
  // weight: design
  // by: mac-lead lead
  // settles: The unproven-call component's own check, once that component is designed and built.
  defineAssumption({
    "id": "A5",
    "title": "An unproven call has somewhere to wait on the Mac",
    "sources": [
      {
        "href": "index.html#A5",
        "excerpt": "The Router's tool interface keeps no state between calls and has nowhere to park one"
      }
    ],
    "statement": "The Router's tool interface keeps no state between calls and has nowhere to park one. Unproven calls are a later component in the owner's order of 22 November (D31); that component builds the parked-call ledger, its ticket and its read. No deliverable for it exists yet.",
    "status": "open",
    "by": {
      "alias": "mac-lead",
      "role": "lead"
    },
    "weight": "design",
    "settles": "The unproven-call component's own check, once that component is designed and built: a parked call approved, declined, left for an hour, changed after parking, retried after a lost response, and a full-access call, which is the unproven-call case of check V7."
  }),
  // weight: design
  // by: central-lead lead
  // settles: Repeat the Mac Lead’s source review for each provider choice to establish how long it applies and where it is kept, leaving the duration unverified wherever the adapter supplies no evidence.
  defineAssumption({
    "id": "A4",
    "title": "How long each provider really applies a choice",
    "sources": [
      {
        "href": "index.html#A4",
        "excerpt": "Read from source at main cfbeaa5b4 by the Mac"
      }
    ],
    "statement": "Read from source at main cfbeaa5b4 by the Mac Lead's helper, not re-checked by the Mac Lead or by me: a provider's label does not say how long a choice lasts. Codex's accept-for-session is translated as 'always' and is session-only; Codex's 'once' for a permissions request is a grant for the whole turn; Codex has a kept allow and a kept deny written to its own rules file, where the effect can succeed before the write fails; Claude's 'always' is session-only for file updates and really writes the agent's settings for some others; Cursor's 'always' is not established. So the option model carries the adapter's stated duration and place, with 'not verified' as an honest value, and nothing in central reads a label.",
    "status": "confirmed",
    "by": {
      "alias": "central-lead",
      "role": "lead"
    },
    "weight": "design",
    "settledBy": "mac-lead, from an independent source review at main 30b864735 on 26 November 2026, with the merged option type and two mapping lines read by the Lead",
    "resolution": {
      "href": "evidence/2026-11-26-a4-source-review.md",
      "excerpt": "Count is **4 holds, 0 does not hold, 1 cannot be established**"
    }
  })
] as const;
