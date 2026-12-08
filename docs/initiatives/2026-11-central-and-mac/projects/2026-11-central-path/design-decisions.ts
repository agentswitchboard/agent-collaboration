import { defineRuling } from './design-sdk.generated.ts';

export default [
  defineRuling({
    "id": "D8",
    "title": "Central's wire types reach TypeScript consumers through Specta",
    "sources": [
      {
        "href": "index.html#D8",
        "excerpt": "if we an sue spe3cta zod and get 90% ther ths tgodo right /",
        "verbatim": true
      }
    ],
    "statement": "TypeScript consumers of central's wire, sign-in first, get their types generated from central's Rust types by Specta, with Zod schemas from Specta where it can produce them. Reaching most of the way by generation is the target. Rules generation cannot express are written as transforms on the TypeScript side. Nothing is written by hand that generation can produce. Central's JSON Schema export with fixtures and negatives stays.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "index.html#D8",
        "excerpt": "if we an sue spe3cta zod and get 90% ther ths tgodo right /",
        "verbatim": true
      }
    }
  }),
  defineRuling({
    "id": "D11",
    "title": "A Mac silent for 60 days is no longer enrolled",
    "sources": [
      {
        "href": "index.html#D11",
        "excerpt": "Let's set it to 60 days",
        "verbatim": true
      }
    ],
    "statement": "An enrollment ends as idle when a credential request arrives 60 days or more after the previous one. Every renewal restarts the count, so a Mac that talks to central stays enrolled. Main had 30 days.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-22",
      "source": {
        "href": "index.html#D11",
        "excerpt": "Let's set it to 60 days",
        "verbatim": true
      }
    }
  }),
  defineRuling({
    "id": "D13",
    "title": "Central keeps the duty to tell sign-in of a removed Mac in the engine's existing tables",
    "sources": [
      {
        "href": "index.html#D13-source",
        "excerpt": "in the engine's existing tables",
        "verbatim": true
      }
    ],
    "statement": "Central writes down that sign-in still has to be told a Mac's enrollment ended in the engine's existing tables (engine_due_entries and engine_work_attempts), as one more timed kind beside wakes, automations, direct messages, system-message expiry and approval expiry.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-25",
      "source": {
        "href": "index.html#D13-source",
        "excerpt": "in the engine's existing tables",
        "verbatim": true
      }
    }
  })
] as const;
