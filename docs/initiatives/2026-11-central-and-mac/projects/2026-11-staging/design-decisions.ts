import { defineRuling, defineChoice } from './design-sdk.generated.ts';

export default [
  defineRuling({
    "id": "D1",
    "title": "The central Lead stands staging up without asking each time",
    "sources": [
      {
        "href": "index.html#D1",
        "excerpt": "yes deploy and do what ever you want for stagign",
        "verbatim": true
      }
    ],
    "statement": "The central Lead deploys to staging and arranges staging without asking each time. Production is not part of it.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "index.html#D1",
        "excerpt": "yes deploy and do what ever you want for stagign",
        "verbatim": true
      }
    }
  }),
  // weight: design
  defineRuling({
    "id": "D2",
    "title": "Two pairs, each central with its sign-in",
    "sources": [
      {
        "href": "index.html#D2",
        "excerpt": "Two pairs"
      }
    ],
    "statement": "Cloudflare: a public Worker that owns the storage and takes only the Macs' link, a private Worker that takes only sign-in's calls, the sign-in Worker bound to it. Second Mac: central as a standing process next to sign-in's Node service, both behind the private network's HTTPS.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "The shape is already in the code on main; a Router dials central directly on both hosts.",
      "decidedOn": "2026-11-21",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D3",
    "title": "New names for everything, and storage is shown to be new",
    "sources": [
      {
        "href": "index.html#D3",
        "excerpt": "storage is shown to be new"
      }
    ],
    "statement": "After each Worker is created, what it owns and what it is bound to are read back before the next step.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "On Cloudflare storage belongs to the Worker that declares it, so a new name is necessary and not enough.",
      "decidedOn": "2026-11-21",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D4",
    "title": "A written procedure with a private record is the safety check, not the deploy wrapper on main",
    "sources": [
      {
        "href": "index.html#D4",
        "excerpt": "safety check"
      }
    ],
    "statement": "Standing a pair up follows the procedure on the page.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "The wrapper runs any command it is given, has no list of allowed targets, checks neither bindings nor trust settings, and nothing calls it.",
      "decidedOn": "2026-11-21",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D5",
    "title": "Every stand-up is an attempt, and a rehearsal never becomes the proof's pair",
    "sources": [
      {
        "href": "index.html#D5",
        "excerpt": "never becomes the proof"
      }
    ],
    "statement": "An attempt has a number, a purpose and names, folders and storage no other attempt uses; the proof's pair is a new attempt built from the commits both Leads named; every attempt ends with a take-down of only what it created.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "A rehearsal finds what is wrong with the procedure cheaply; relabeling one as the proof would carry its state and its build.",
      "decidedOn": "2026-11-21",
      "sourceKind": "author"
    }
  }),
  // weight: design
  defineRuling({
    "id": "D6",
    "title": "Where the private record lives and who reads it",
    "sources": [
      {
        "href": "index.html#D6",
        "excerpt": "private operations repository"
      }
    ],
    "statement": "Each attempt's record is a folder in the private operations repository: the approved account, the names it may create, the names nothing may touch, every non-secret setting, and the saved output of each step. Secrets are only in the vault. Readers: the owner, the two Leads and their helpers.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "The owner's decision of 15 October, as the Lead noted it, puts staging's real names in the private operations repository and out of the public one.",
      "decidedOn": "2026-11-21",
      "sourceKind": "author"
    }
  }),
  defineRuling({
    "id": "D7",
    "title": "On Cloudflare, central is not on the internet",
    "sources": [
      {
        "href": "index.html#D7",
        "excerpt": "central worker is behind authentication worker"
      }
    ],
    "statement": "The sign-in service is the only way in and central is not on the internet. A Mac's Router dials sign-in, which passes the connection to central untouched; central still checks the machine's token itself.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-01",
      "source": {
        "href": "index.html#D7",
        "excerpt": "central worker is behind authentication worker"
      }
    }
  }),
  defineRuling({
    "id": "D8",
    "title": "Central gets sign-in's keys over the private link",
    "sources": [
      {
        "href": "../../history/big-rocks.html#rock-3",
        "excerpt": "Move to private",
        "verbatim": true
      }
    ],
    "statement": "Central gets sign-in's public keys over the private link between the two services, not from sign-in's public address: sign-in gains one private entry that serves only its public keys, central gains one private binding to it and loses the setting that names the public address, no fallback is left, and sign-in deploys first. This applies project D31 to the key fetch.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-24",
      "source": {
        "href": "../../history/big-rocks.html#rock-3",
        "excerpt": "Sign-in gains one private entry that serves only its public keys.",
        "verbatim": true
      }
    }
  }),
  defineRuling({
    "id": "D9",
    "title": "One canonical domain, and one subdomain level for sign-in hosts",
    "sources": [
      {
        "href": "index.html#D9",
        "excerpt": "yes .com conanoncial"
      }
    ],
    "statement": "getagentswitchboard.com is canonical and getagentswitchboard.dev redirects to it. The sign-in hosts are the production sign-in address and the Cloudflare staging address: one subdomain level only, because Universal SSL does not cover nested names.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-20",
      "source": {
        "href": "index.html#D9",
        "excerpt": "yes .com conanoncial"
      }
    }
  }),
  // weight: design
  defineRuling({
    "id": "D10",
    "title": "The staging Tokio pair runs on the second Mac, with the machine name as its passkey rpID",
    "sources": [
      {
        "href": "index.html#D10",
        "excerpt": "Two calls for the STAGING Tokio pair only"
      }
    ],
    "statement": "The staging Tokio pair runs on the second Mac. Its passkey rpID is the machine name, the Tokio staging host's tailnet name. This says nothing about the product's self-hosted rpID at the owner's work.",
    "authority": {
      "state": "agent-decided",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      },
      "weight": "design",
      "rationale": "Reversible on staging. If the owner later prefers the tailnet domain, the cost is re-registering the staging passkeys. One host per rpID, as with the production and Cloudflare staging addresses. The owner has been told and can overrule it.",
      "decidedOn": "2026-11-21",
      "sourceKind": "author"
    }
  }),
  // weight: owner
  defineChoice({
    "id": "D11",
    "title": "Who agents sign in as on staging",
    "sources": [
      {
        "href": "decision-who-agents-sign-in-as.html#D11",
        "excerpt": "Who agents sign in as on staging"
      },
      {
        "href": "../../work-logs/worklog-2026-11-28.html#staging-D11",
        "excerpt": "dedicated agent-owned staging account"
      }
    ],
    "question": "Every person-side step of a staging check ends at your Google account, your second factor and an unlocked screen. Who do agents sign in as on staging so that the checks run without you? Until it is chosen, every proof on staging that needs a person waits for you to be at your Mac.",
    "options": [
      {
        "id": "owner-saved-login",
        "title": "Agents use the login you already made on staging, as you"
      },
      {
        "id": "agents-own-person",
        "title": "Staging's owner is an account that belongs to the agents, with its authenticator secret and passkey in the agents' vault"
      },
      {
        "id": "staging-only-entry",
        "title": "A staging-only way in, written into sign-in's code and switched on only by staging's configuration"
      }
    ],
    "recommended": {
      "option": "agents-own-person",
      "by": {
        "alias": "mac-lead",
        "role": "lead"
      }
    },
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-28",
      "source": {
        "href": "../../work-logs/worklog-2026-11-28.html#staging-D11",
        "excerpt": "dedicated agent-owned staging account"
      },
      "chosen": "agents-own-person",
      "decision": "Staging's configured owner is a dedicated agent-owned staging account in the agents' vault, testing Turnstile compatibility first before any sign-in code change (Recovery Review b667d961)."
    }
  }),
  defineRuling({
    "id": "D12",
    "title": "Dedicated empty Cloudflare staging account with scoped API token and workers.dev issuer",
    "sources": [
      {
        "href": "../../work-logs/worklog-2026-11-28.html#staging-D12",
        "excerpt": "dedicated empty Cloudflare staging account with a scoped account API token and a workers.dev issuer"
      }
    ],
    "statement": "A dedicated empty Cloudflare staging account with a scoped account API token and a workers.dev issuer is approved for the Cloudflare staging pair, amending D9 for that staging pair only while real account and subdomain names stay exclusively in the private operations repository per D6.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-28",
      "source": {
        "href": "../../work-logs/worklog-2026-11-28.html#staging-D12",
        "excerpt": "dedicated empty Cloudflare staging account with a scoped account API token and a workers.dev issuer"
      }
    }
  }),
  defineRuling({
    "id": "D13",
    "title": "Finish empty-account Cloudflare Account C (a03) first, then bring up Tokio pair (a02) right after",
    "sources": [
      {
        "href": "../../work-logs/worklog-2026-11-28.html#staging-D13",
        "excerpt": "finish empty-account Cloudflare Account C (a03) first to prove Milestone 1"
      }
    ],
    "statement": "Finish empty-account Cloudflare Account C (a03) first to prove Milestone 1, and bring up the second Mac Tokio staging pair (a02) right after (same milestone or M1b), preserving both-hosts release proof (R14) (Recovery Review b667d961).",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-28",
      "source": {
        "href": "../../work-logs/worklog-2026-11-28.html#staging-D13",
        "excerpt": "finish empty-account Cloudflare Account C (a03) first to prove Milestone 1"
      }
    }
  }),
  defineRuling({
    "id": "D14",
    "title": "Reconciled C8 + a03 ruling: Central stays workers_dev: false behind CENTRAL_LINK + SignInJwks; Sign-in ONLY uses *.workers.dev on a03",
    "sources": [
      {
        "href": "../../work-logs/worklog-2026-11-28.html#staging-D14",
        "excerpt": "workers_dev: false"
      }
    ],
    "statement": "Reconciling C8 and a03 staging: Central stays workers_dev: false behind CENTRAL_LINK and private SignInJwks, keeping staging/D7 fully intact. On a03 (zones: 0), Sign-in ONLY uses *.workers.dev while its 1 existing D1 database stays untouched.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-28",
      "source": {
        "href": "../../work-logs/worklog-2026-11-28.html#staging-D14",
        "excerpt": "workers_dev: false"
      }
    }
  }),
  defineRuling({
    "id": "D15",
    "title": "Superseding D7/D14 WebSocket proxy on a03: Central public Worker serves segregated direct /ws/web, /ws/cli, and /link behind its pre-DO gate while central-link stays private",
    "sources": [
      {
        "href": "../2026-11-people-without-relay/design-decisions.ts",
        "excerpt": "people-without-relay/D2: Segregated direct WebSocket ingress (/ws/web and /ws/cli) with pre-DO Worker gate and zero WebSocket proxies in Sign-in"
      }
    ],
    "statement": "Following people-without-relay/D2 (codex-router PR #481, merged eea376f60, and switchboard-public PR #29), Sign-in drops CENTRAL_LINK and proxies zero WebSockets. On Cloudflare a03 (zones: 0), Central's storage/public Worker serves /v1/organizations/{org}/ws/web, /ws/cli, and /link directly on its workers.dev origin behind the pre-DO Worker verification gate, Central's private link Worker stays workers_dev: false / preview_urls: false behind Sign-in's CENTRAL service binding, Sign-in exposes SignInJwks privately to Central via SIGN_IN_KEYS, and the 1 pre-existing D1 database (recorded in the private operations repository) stays untouched.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-11-29",
      "source": {
        "href": "../2026-11-people-without-relay/design-decisions.ts",
        "excerpt": "people-without-relay/D2: segregated direct /ws/web + /ws/cli with pre-DO Worker gate and zero WebSocket proxies in Sign-in"
      }
    }
  }),
  defineRuling({
    "id": "D16",
    "title": "The owner is never in the hot path of a staging sign-in or approval; staging may switch Turnstile off, and production fails closed",
    "sources": [
      {
        "href": "../../handoffs/2026-12-02-staging-live-multi-mac-commission.md",
        "excerpt": "Owner must NEVER be in the hot path for any staging login or approval test, ever. Disabling Turnstile in staging as an explicit configuration option is OWNER-AUTHORIZED"
      }
    ],
    "statement": "Staging sign-in and approval checks run without the owner. Staging may switch Turnstile off through an explicit configuration option. The sign-in configuration refuses that option at parse on every issuer that is not loopback, *.workers.dev or a *.ts.net tailnet host, so a production domain cannot run without Turnstile. Agents do not cross a CAPTCHA or other anti-bot gate. This ruling authorizes only the staging Turnstile-off option; it does not widen any other staging lock, and the staging verification entry stays loopback and *.workers.dev only (Initiative Lead, 2 December, 11:38 EST). This supersedes the person-steps brief of 2 December (option B).",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-accepted",
      "decidedOn": "2026-12-02",
      "source": {
        "href": "../../handoffs/2026-12-02-staging-live-multi-mac-commission.md",
        "excerpt": "Production domains (anything other than explicit staging/non-production hosts: loopback, *.workers.dev, and private *.ts.net tailnet hosts) MUST fail closed at schema parse"
      }
    }
  }),
  defineChoice({
    "id": "D17",
    "title": "Allow staging verification entry on the second Mac's tailnet host",
    "sources": [
      {
        "href": "../../decisions-2026-12-02-owner-review.html",
        "excerpt": "Google answered 'Couldn't sign you in. This browser or app may not be secure.' right after email entry on the second Mac staging pair."
      }
    ],
    "question": "PR #41 removed Cloudflare Turnstile on the second Mac's staging pair (a02), but Google itself blocked automated Chrome with 'This browser or app may not be secure.' May the staging verification entry—today allowed only on loopback and *.workers.dev—also be allowed on https://<machine>.<tailnet>.ts.net?",
    "options": [
      {
        "id": "allow-tailnet-entry",
        "title": "Allow staging verification entry on https://<machine>.<tailnet>.ts.net (same 2-label lock as Turnstile-off)"
      },
      {
        "id": "human-google-passkey",
        "title": "Keep entry restricted; owner signs in once with Google on the second Mac and registers a passkey"
      },
      {
        "id": "leave-a02-open",
        "title": "Leave the entry unchanged and keep the second Mac's two-Mac proof and DEL-03 open"
      }
    ],
    "recommended": {
      "option": "allow-tailnet-entry",
      "by": {
        "alias": "central-lead",
        "role": "lead"
      }
    },
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-12-02",
      "chosen": "allow-tailnet-entry",
      "decision": "Allow staging verification entry on https://<machine>.<tailnet>.ts.net (same 2-label lock as Turnstile-off)",
      "source": {
        "href": "../../decisions-2026-12-02-owner-review.html#staging%2FD17-answer",
        "excerpt": "what you nee dto do ? can yo unot do it?",
        "verbatim": true
      }
    }
  })
] as const;
