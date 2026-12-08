import {
  defineCheck,
  defineNeed,
  defineRealization,
  defineRule,
} from '../design-sdk.generated.ts';

export default [
  defineNeed({
    id: 'U14',
    title: 'Transient sign-in outages never brick an enrolled Mac link',
    statement:
      'An enrolled Mac survives transient 5xx and 429 sign-in edge outages by backing off and retrying without latching a permanent renewal fault.',
  }),

  defineRule({
    id: 'R46',
    title: 'Transient sign-in 429 and 5xx outages back off without latching a renewal fault',
    statement:
      'Sign-in HTTP 429, 500, 502, 503, and 504 responses classify as transient Unavailable before reading the response body so renewal backs off without latching self.fault.',
    serves: ['U14'],
    governedBy: ['D39'],
    cases: [
      {
        given: 'headers for 429, 500, 502, 503, or 504 with optional Retry-After where the response body is >64 KiB or withheld indefinitely',
        expect:
          'SignInClient::request returns Unavailable(retry_after) immediately from headers without reading the body and decode_poll classifies those same statuses unconditionally as Unavailable',
      },
      {
        given: 'a headerless transient 5xx on the LinkDriver dial path versus on a welcomed-socket renewal followed by a 200 rotated grant on a fresh connection',
        expect:
          'RenewalFacts leaves self.fault as None; dial loop waits lease_worker 30s fallback (LinkDriver >=1s floor), welcomed socket emits RenewalUnavailable (marking renewal Refused until the existing lease deadline drives re-acquisition unchanged), and retry commits the successor generation',
      },
      {
        given: '400 invalid_grant, 400 invalid_client, malformed 200 JSON, or excluded 501 status',
        expect:
          '400 invalid_grant and invalid_client still retire the enrollment and malformed 200 or 501 still produce terminal invalid classification unchanged',
      },
    ],
  }),

  defineRealization({
    id: 'M1',
    title: 'Header-first transient 429/5xx classification in SignInClient and sign_in_answers',
    statement:
      'SignInClient::request returns Unavailable(retry_after) from 429/500/502/503/504 headers before reading body chunks and sign_in_answers::decode_poll maps those statuses unconditionally to Unavailable.',
    realizes: ['R46'],
    governedBy: ['D39'],
  }),

  defineCheck({
    id: 'V14',
    title: 'Zero-byte header-first sign-in 429/5xx classification, <=300s post-rotation replay recovery, and separate dial vs welcomed-socket recovery',
    statement:
      'Zero-body-byte headers-only 429/500/502/503/504 responses classify strictly below SIGN_IN_WAIT; pre-rotation and post-rotation-commit failures recover at <=300s (retiring >300s) across separate dial and welcomed-socket paths while 400/501/malformed-200/oversized stay terminal.',
    checks: ['R46'],
    journey:
      'needed: switchboard-machine-enrollment loopback streaming HTTP + switchboard-link-lease + switchboard-central-link LinkDriver timed recovery tests (lasting)',
    unverified:
      'Live Cloudflare edge failover latency depends on external CDN routing and is modeled deterministically via loopback streaming fixtures and injected RuntimeClock.',
    cases: [
      {
        given: 'loopback sign-in sending 429, 500, 502, 503, and 504 headers (with and without Retry-After) while withholding ALL body bytes (0 body bytes written) under an assertion deadline strictly below SIGN_IN_WAIT, plus a separate 70 KiB 503 body test',
        expect:
          'SignInClient returns Unavailable(retry_after) before SIGN_IN_WAIT with zero body bytes read (a build reading even one chunk or relying on SIGN_IN_WAIT timeout fails); the separate 70 KiB 503 also classifies as Unavailable rather than OversizedRefreshReply',
      },
      {
        given: 'transient 5xx driven separately across (a) dial loop (30s fallback, Retry-After shorter/longer than remaining lease) and (b) welcomed-socket renewal (RenewalUnavailable -> Refused until existing lease deadline), testing BOTH pre-rotation failure AND response loss after a real Sign-in rotation commit at <=300s vs >300s',
        expect:
          'self.fault stays None for transient 429/5xx; dial and welcomed paths follow their distinct timers; post-commit response loss at <=300s (equality permitted subject to remaining validity checks) recovers the same successor generation durably, while retry >300s receives 400 invalid_grant and retires the enrollment cleanly',
      },
      {
        given: '400 invalid_grant, 400 invalid_client, malformed 200 JSON, oversized >64 KiB non-transient 200, and excluded 501 status controls',
        expect:
          '400 invalid_grant and invalid_client retire the enrollment, malformed 200 and 501 keep terminal invalid classification, and oversized non-transient replies preserve their distinct OversizedRefreshReply failure without latching RenewalFacts.fault',
      },
    ],
  }),
];
