import { defineDesign, defineNeed, defineRule, defineCheck } from './design-sdk.generated.ts';

export default defineDesign({
  "pages": [
    {
      "id": "home",
      "title": "Link and Mac core",
      "href": "index.html",
      "icon": "globe"
    }
  ],
  "mapGroups": [],
  records: [
  defineNeed({
    "id": "U14",
    "title": "Proven by tests that exercise the behaviour",
    "statement": "The behaviour is proven by tests that exercise it, including property tests and simulated-network tests."
  })
  ],
});
