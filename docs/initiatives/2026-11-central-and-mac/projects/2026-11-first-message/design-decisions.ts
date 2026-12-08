import { defineRuling } from './design-sdk.generated.ts';

export default [
  defineRuling({
    "id": "D1",
    "title": "Real code, once",
    "sources": [
      {
        "href": "index.html#D1",
        "excerpt": "proof needs to rkun on real code even if its a subseciotn of the system. we can t spend time verifing things multiple times.",
        "verbatim": true
      }
    ],
    "statement": "The proof runs once on the final code of the path.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "index.html#D1",
        "excerpt": "proof needs to rkun on real code even if its a subseciotn of the system. we can t spend time verifing things multiple times.",
        "verbatim": true
      }
    }
  }),
  defineRuling({
    "id": "D2",
    "title": "Cloudflare and Tokio, the second in the private network",
    "sources": [
      {
        "href": "index.html#D2",
        "excerpt": "we gonna nee dot test tokio and cloduflare. lcoudare is how ill rkun thsi at home and eventukallyd eploy as product for work i nee dotkio",
        "verbatim": true
      }
    ],
    "statement": "Both hosts, with Tokio inside a private network. Running the identical journey against each is the Lead's application.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "index.html#D2",
        "excerpt": "we gonna nee dot test tokio and cloduflare. lcoudare is how ill rkun thsi at home and eventukallyd eploy as product for work i nee dotkio",
        "verbatim": true
      }
    }
  }),
  defineRuling({
    "id": "D3",
    "title": "The proof runs on the transient rule",
    "sources": [
      {
        "href": "index.html#D3",
        "excerpt": "ok proof betwen is delvirable thst transient /  then yes",
        "verbatim": true
      }
    ],
    "statement": "The first proof runs before central creates sessions, on the transient rule.",
    "authority": {
      "state": "owner-decided",
      "sourceKind": "owner-words",
      "decidedOn": "2026-11-21",
      "source": {
        "href": "index.html#D3",
        "excerpt": "ok proof betwen is delvirable thst transient /  then yes",
        "verbatim": true
      }
    }
  })
] as const;
