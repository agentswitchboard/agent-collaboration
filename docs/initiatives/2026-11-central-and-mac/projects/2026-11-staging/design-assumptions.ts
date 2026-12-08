import { defineAssumption } from './design-sdk.generated.ts';

export default [
  // weight: design
  // by: central-lead lead
  // settledBy: mac-lead
  defineAssumption({
    "id": "A1",
    "title": "The owner logs the Cloudflare tool in",
    "sources": [
      {
        "href": "index.html#A1",
        "excerpt": "not logged in"
      }
    ],
    "statement": "The tool reports it is not logged in on this Mac and the agents' vault holds no Cloudflare deploy token; only the owner's browser login makes a deploy possible.",
    "status": "confirmed",
    "by": {
      "alias": "central-lead",
      "role": "lead"
    },
    "weight": "design",
    "settledBy": "mac-lead",
    "resolution": {
      "href": "index.html#A1",
      "excerpt": "Confirmed on 24 November 2026 by the Lead from the kept records"
    }
  }),
  // weight: design
  // by: central-lead lead
  // settledBy: mac-lead
  defineAssumption({
    "id": "A2",
    "title": "Which Cloudflare account is the approved one, and what is in it",
    "sources": [
      {
        "href": "index.html#A2",
        "excerpt": "approved account"
      }
    ],
    "statement": "The approved account is the one that holds the domain set aside for this system; nobody could list it without the login, and the old staging and production are there under names not yet seen.",
    "status": "confirmed",
    "by": {
      "alias": "central-lead",
      "role": "lead"
    },
    "weight": "design",
    "settledBy": "mac-lead",
    "resolution": {
      "href": "index.html#A2",
      "excerpt": "Settled on 24 November 2026 by the Lead from the kept records"
    }
  }),
  // weight: design
  // by: central-lead lead
  // settles: Run T3 from the first Mac against a throwaway WebSocket server behind the private network’s HTTPS and confirm the certificate is issued and the upgrade passes and stays up before the temporary mapping is removed.
  defineAssumption({
    "id": "A3",
    "title": "The private network's HTTPS carries a WebSocket to central",
    "sources": [
      {
        "href": "index.html#A3",
        "excerpt": "WebSocket"
      }
    ],
    "statement": "A certificate name and no serving configured are reported on both Macs; that a certificate is issued and an upgrade passes is measured before central is started there.",
    "status": "open",
    "by": {
      "alias": "central-lead",
      "role": "lead"
    },
    "weight": "design",
    "settles": "Run T3 from the first Mac against a throwaway WebSocket server behind the private network’s HTTPS and confirm the certificate is issued and the upgrade passes and stays up before the temporary mapping is removed."
  }),
  // weight: design
  // by: central-lead lead
  // settles: Try saving the private-network HTTPS return address in the owner’s Google Console and check that Google accepts it.
  defineAssumption({
    "id": "A4",
    "title": "Google accepts the private network's host as a return address",
    "sources": [
      {
        "href": "index.html#A4",
        "excerpt": "return address"
      }
    ],
    "statement": "Shown when the owner saves the address in Google's console; the Sign-in Lead's to learn.",
    "status": "open",
    "by": {
      "alias": "central-lead",
      "role": "lead"
    },
    "weight": "design",
    "settles": "Try saving the private-network HTTPS return address in the owner’s Google Console and check that Google accepts it."
  }),
  // weight: design
  // by: central-lead lead
  // settles: Read back sign-in’s two binding targets and use V2 and V3 to verify that the private call reaches the private Worker and a Mac dialing sign-in reaches Central’s storage Worker link.
  defineAssumption({
    "id": "A5",
    "title": "Sign-in reaches both of central's entries, each by its own binding",
    "sources": [
      {
        "href": "index.html#A5",
        "excerpt": "its binding for connections must point at the storage Worker"
      }
    ],
    "statement": "Central's storage Worker takes a Mac's link and its private build takes only sign-in's thirteen paths, so sign-in's Worker needs one binding to each. No central code changes; open until the Sign-in Lead confirms.",
    "status": "open",
    "by": {
      "alias": "central-lead",
      "role": "lead"
    },
    "weight": "design",
    "settles": "Read back sign-in’s two binding targets and use V2 and V3 to verify that the private call reaches the private Worker and a Mac dialing sign-in reaches Central’s storage Worker link."
  }),
  // weight: design
  // by: central-lead lead
  // settles: Read the approved Cloudflare account’s plan and usage for the rehearsal and proof pair and check whether either incurred a charge beyond the paid plan.
  defineAssumption({
    "id": "A6",
    "title": "What a rehearsal and the proof's pair cost",
    "sources": [
      {
        "href": "index.html#A6",
        "excerpt": "plan or usage"
      }
    ],
    "statement": "Unknown; the account's plan and usage are not seen. Estimated at nothing beyond the plan already paid for; a rehearsal is taken down within two days or before the proof's attempt.",
    "status": "open",
    "by": {
      "alias": "central-lead",
      "role": "lead"
    },
    "weight": "design",
    "settles": "Read the approved Cloudflare account’s plan and usage for the rehearsal and proof pair and check whether either incurred a charge beyond the paid plan."
  }),
  // weight: design
  // by: sign-in-lead lead
  // settles: Try saving the Tokio staging host’s tailnet HTTPS callback URL and origin in the owner’s Google Console and see whether the OAuth client accepts them.
  defineAssumption({
    "id": "A7",
    "title": "Google accepts a tailnet HTTPS name as a redirect URI",
    "sources": [
      {
        "href": "index.html#A7",
        "excerpt": "ts.net is on the Public Suffix List"
      }
    ],
    "statement": "Google's OAuth client accepts the Tokio staging host's tailnet callback URL as an authorized redirect URI, and its origin. ts.net is on the Public Suffix List, the name is HTTPS, it isn't an IP, and its TLD is .net. Nobody has saved such a URI yet.",
    "status": "open",
    "by": {
      "alias": "sign-in-lead",
      "role": "lead"
    },
    "weight": "design",
    "settles": "Try saving the Tokio staging host’s tailnet HTTPS callback URL and origin in the owner’s Google Console and see whether the OAuth client accepts them."
  }),
  // weight: design
  // by: sign-in-lead lead
  // settles: Read back the Google client settings for the Cloudflare and Tokio staging redirect URIs and origins and check the GitHub staging app’s settings to see whether they need the same update.
  defineAssumption({
    "id": "A8",
    "title": "The owner adds the new hosts to the Google client and the GitHub staging app",
    "sources": [
      {
        "href": "index.html#A8",
        "excerpt": "Console only"
      }
    ],
    "statement": "The Google OAuth client (in the owner's Google Cloud project) today allows only the old staging address, and its redirect list can be changed only in the Google Console. The owner adds the redirect URIs and origins for the Cloudflare staging address and the Tokio staging host's tailnet name there. The GitHub staging app most likely needs the same change; the Sign-in Lead confirms that before asking.",
    "status": "open",
    "by": {
      "alias": "sign-in-lead",
      "role": "lead"
    },
    "weight": "design",
    "settles": "Read back the Google client settings for the Cloudflare and Tokio staging redirect URIs and origins and check the GitHub staging app’s settings to see whether they need the same update."
  })
] as const;
