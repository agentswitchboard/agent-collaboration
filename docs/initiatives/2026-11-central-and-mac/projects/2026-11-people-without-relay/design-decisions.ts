import { defineChoice, defineRuling } from './design-sdk.generated.ts';

export default [
  // weight: owner
  defineChoice({
    id: 'D1',
    title: 'Whether Specta generates browser person-call types or only internal central-to-sign-in types',
    sources: [
      {
        href: 'decision-specta-browser-types.html#D1',
        excerpt: 'Two 24 November rulings directly contradict each other',
      },
    ],
    question:
      'Two 24 November rulings contradict each other: central-foundation/D12 restricts Specta+Zod to internal central-to-sign-in calls with no generated TypeScript for person calls, while sign-in/D17 generates browser person-page types from Rust with Specta. Which rule governs DEL-16 and DEL-19?',
    options: [
      {
        id: 'specta-for-browser-person-calls',
        title:
          "Keep sign-in/D17: generate browser person-WebSocket types from central's Rust types with Specta, while DEL-16 still removes all signed-relay person types",
      },
      {
        id: 'internal-link-only-handwritten-browser-types',
        title:
          'Keep central-foundation/D12 strictly: Specta+Zod covers only internal central-to-sign-in calls, and the browser person page uses hand-written TypeScript shapes checked against real central',
      },
    ],
    recommended: {
      option: 'specta-for-browser-person-calls',
      by: {
        alias: 'initiative-lead',
        role: 'lead',
      },
    },
    authority: {
      state: 'owner-decided',
      sourceKind: 'owner-words',
      decidedOn: '2026-11-28',
      chosen: 'internal-link-only-handwritten-browser-types',
      decision: 'Keep central-foundation/D12 strictly: Specta+Zod covers only internal central-to-sign-in calls, and the browser person page uses hand-written TypeScript shapes checked against real central',
      source: {
        href: 'decision-specta-browser-types.html#people-without-relay%2FD1-answer',
        excerpt: 'I want to make it absolutely clear: there is no communication from central to the authentication service. Replication service is almost for authentication. All the other after‑authentication locations that central needs, with any of the clients, need to go through WebSocket. The Specta types are for when and how the authentication service needs to communicate with central. No client routing goes through the authentication service. I don\'t know if I\'m being clear. Yeah, do not ask questions.',
        verbatim: true
      }
    },
  }),
  defineRuling({
    id: 'D2',
    title: 'Segregated direct /ws/web and /ws/cli on Central with a pre-DO Worker cryptographic gate and zero WebSocket proxies in Sign-in',
    sources: [
      {
        href: 'decision-specta-browser-types.html#people-without-relay%2FD1-answer',
        excerpt: 'All the other after-authentication locations that central needs, with any of the clients, need to go through WebSocket. No client routing goes through the authentication service.',
      },
    ],
    statement:
      'Sign-in serves zero WebSocket proxies (CENTRAL_LINK and worker-machine-link are removed) and mints short-lived single-use link tokens at POST /api/fleet/organizations/:org/ws/web-token (browser cookie + H3 CSRF + 30/60 rate limit) and /ws/cli-token (DPoP-bound EdDSA + org lock + 30/60 rate limit), returning exact {token, url} and accepting optional {"previousAttempt":"not-opened"} for single cold-restart recovery. Browsers and CLI dial Central directly at /v1/organizations/:org/ws/web and /ws/cli (retired /person-link returns 404). Central enforces a pre-DO Worker cryptographic gate (Origin, upgrade, query, JWKS signature, distinct audience, org claim, exp) before touching any Durable Object, repeats all checks inside CentralObject with atomic replay tracking in 0016_login_used_client_link_jtis, and sets Hibernation ping->pong auto-response in CentralObject::new(). Landed on codex-router main in PR #481 (eea376f60, v0.1.173) and paired with switchboard-public DEL-19.',
    authority: {
      state: 'owner-decided',
      sourceKind: 'owner-accepted',
      decidedOn: '2026-11-29',
      source: {
        href: 'decision-specta-browser-types.html#people-without-relay%2FD1-answer',
        excerpt: 'No client routing goes through the authentication service.',
      },
    },
  }),
] as const;
