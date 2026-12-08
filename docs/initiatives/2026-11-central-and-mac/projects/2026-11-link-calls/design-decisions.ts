import { defineChoice, defineRuling } from './design-sdk.generated.ts';

export default [
  defineRuling({
    "id": "D38",
    "title": "Where a Mac keeps its one machine id (superseded on storage DB by initiative/D110)",
    "sources": [
      {
        "href": "../2026-11-mac-side/decision-machine-id-home.html#link-calls/D38",
        "excerpt": "the three places it could live differ in what resets it"
      }
    ],
    "statement": "Superseded on storage database by owner ruling initiative/D110 (2026-12-04): machine_identity (machine_id + enrollment_sealed) and universal session_credentials live exclusively in dedicated chmod 0600 credentials.sqlite wrapped by the Keychain/VM AES-256-GCM envelope key, while machine_local.sqlite holds delivery queues only with ZERO auth secrets. Historical text: The machine id is made once and kept as a row in the Router's own database, with the encrypted device-login credential keyed to that id and enrollment.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-22",
      "source": {
        "href": "../2026-11-mac-side/decision-machine-id-home.html#link-calls/D38",
        "excerpt": "the three places it could live differ in what resets it"
      }
    }
  }),
  defineChoice({
    "id": "D39",
    "title": "Classify HTTP 429 and transient 500/502/503/504 sign-in replies as Unavailable before body reads",
    "question": "Which HTTP failure statuses from the sign-in edge should back off as transient Unavailable instead of latching permanent renewal self.fault?",
    "options": [
      {
        "id": "retry-429-and-transient-5xx",
        "title": "Classify 429, 500, 502, 503, and 504 from headers before reading body chunks as Unavailable(retry_after)"
      },
      {
        "id": "retry-502-503-504-only",
        "title": "Classify only 429, 502, 503, and 504 as Unavailable and keep 500 as permanent self.fault"
      }
    ],
    "recommended": {
      "option": "retry-429-and-transient-5xx",
      "by": { "alias": "mac-lead", "role": "lead" }
    },
    "authority": {
      "state": "agent-decided",
      "by": { "alias": "mac-lead", "role": "lead" },
      "weight": "design",
      "chosen": "retry-429-and-transient-5xx",
      "decision": "Classify HTTP 429, 500, 502, 503, and 504 in SignInClient::request directly from response headers (before reading body chunks or applying the 64 KiB cap) and unconditionally in sign_in_answers::decode_poll as Unavailable(retry_after), accepting that a persistent server 500 retries at the 30s lease_worker fallback cadence rather than bricking enrolled Macs until restart.",
      "rationale": "A single transient BetterAuth/Cloudflare 500 or proxy 502/503/504 HTML page during deploys must never permanently brick an enrolled Mac link until manual restart; deterministic client/config bugs remain terminal via 400 invalid_grant/invalid_client, malformed 200, and 501.",
      "decidedOn": "2026-12-05",
      "sourceKind": "author"
    }
  }),
];
