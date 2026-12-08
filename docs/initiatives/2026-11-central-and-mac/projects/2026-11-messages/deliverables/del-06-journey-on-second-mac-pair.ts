import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-06",
  "title": "The journey on the second Mac's pair",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-06"
  },
  "scope": {
    "rules": [
      "R21",
      "R22",
      "R23",
      "R24",
      "R25",
      "R26",
      "R27",
      "R28"
    ],
    "issues": [
      { "id": "record-the-commits-and-check-the-builds", "title": "Record the commits and check the builds" },
      { "id": "agree-the-observation-list-with-the-mac-lead-and-sign-in-lead", "title": "Agree on observations with the Mac and sign-in leads" },
      { "id": "run-the-journey-and-keep-what-each-read-returned", "title": "Run the journey and keep what each read returned" }
    ],
    "verificationChecks": [
      "V5",
      "V7"
    ]
  },
  "kind": "core"
});
