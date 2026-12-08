import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-01",
  "title": "The session store and the session events become crates of their own",
  "destination": {
    "page": "../2026-11-mac-side/del-01-store-and-events.html",
    "fragment": "DEL-01"
  },
  "scope": {
    "rules": [
      "R38"
    ],
    "issues": [
      { "id": "clock-repairs-to-the-hub-and-its-test-landed-first-in-their-own-change", "title": "Land hub clock repairs and tests in a separate change" },
      { "id": "two-crates-created-and-six-files-moved-with-tests-migrations-and-rebuild-trigger", "title": "Create two crates and move six files, tests, and migrations" },
      { "id": "test-features-on-both-crates-wired-for-tests-only", "title": "Test features on both crates wired for tests only" },
      { "id": "query-preparation-entry-fixtures-and-migration-path-renamed", "title": "Query preparation entry fixtures and migration path renamed" },
      { "id": "both-crates-in-the-closed-comparison-with-four-refused-graphs", "title": "Both crates in the closed comparison with four refused graphs" },
      { "id": "recorded-module-cycle-relocated-by-hand-and-ratchet-run-normally", "title": "Recorded module cycle relocated by hand and ratchet run normally" },
      { "id": "fixture-database-from-the-pinned-build-opens-with-history-unchanged", "title": "Fixture database from the pinned build opens with history unchanged" },
      { "id": "stored-source-paths-updated", "title": "Stored source paths updated" },
      { "id": "restart-load-attach-journey-and-codex-create-run-on-the-final-build", "title": "Run restart, load, attach, and Codex create on final build" }
    ],
    "verificationChecks": [
      "V5"
    ]
  },
  "implementation": {
    "closedIssues": [
      "clock-repairs-to-the-hub-and-its-test-landed-first-in-their-own-change",
      "two-crates-created-and-six-files-moved-with-tests-migrations-and-rebuild-trigger",
      "test-features-on-both-crates-wired-for-tests-only",
      "query-preparation-entry-fixtures-and-migration-path-renamed",
      "both-crates-in-the-closed-comparison-with-four-refused-graphs",
      "recorded-module-cycle-relocated-by-hand-and-ratchet-run-normally",
      "fixture-database-from-the-pinned-build-opens-with-history-unchanged",
      "stored-source-paths-updated",
      "restart-load-attach-journey-and-codex-create-run-on-the-final-build"
    ],
    "candidate": "91d82475772bc4c303ec127bc3d665542945d7ab"
  },
  "kind": "core",
  "verification": {
    "build": "91d82475772bc4c303ec127bc3d665542945d7ab",
    "outcomes": {
      "V5": {
        "kind": "passed",
        "observation": "An independent Verifier ran the live journey on a signed debug Router at 724604244, against a debug root that already held 72 saved sessions: the same database file across a Host restart, the five migration rows unchanged through both Host runs, the saved Claude session back with its exact setup, the earlier exchange on the kept side of the end-of-history marker after a reload and the new one live, and a Codex create read back by its operation id through the interface and in the store. One assertion of its probe was wider than the rule and failed: a live session-title record carries the earlier marker word, because the title is taken from the first message; no earlier message was replayed live. The commits after 724604244 change tests and audit tooling only and merge main; the checks on 6861af829, whose content the merge commit 91d824757 carries, were green. I compared the five migration files with main by SHA-256 myself. The two clock repairs landed as their own commits inside the same pull request, not as a separate one. Cursor was not run live.",
        "evidence": "../2026-11-mac-side/index.html#DEL-01"
      }
    }
  }
});
