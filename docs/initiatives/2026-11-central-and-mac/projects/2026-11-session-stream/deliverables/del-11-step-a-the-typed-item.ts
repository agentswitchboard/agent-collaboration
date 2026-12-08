import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  kind: 'core',
  id: "DEL-11",
  title: "A · The typed item: what a client reads about a turn, a tool call and its result",
  destination: { page: 'm3-m4-deliverables.html', fragment: 'd-ss11' },
  scope: {
    needs: ["U1","U6","U7","U8"],
    rules: ["R21","R22","R23","R26","R27","R32","R50"],
    designItems: ["M13","M14"],
    issues: [
      { id: "item-types-with-the-body-split-by-owner", title: "Item types with the body split by owner" },
      { id: "tool-action-and-tool-state-types", title: "Tool action and tool state types" },
      { id: "fallback-by-the-version-a-client-asked-for", title: "Fallback by the version a client asked for" },
      { id: "written-examples-for-the-first-day-cases", title: "Written examples for the first-day cases" },
      { id: "sizes-for-cut-text-and-cut-diffs", title: "A bounded-text type that carries its cut marker and full size (a plain string cannot say it was cut), with the caps of D47: message and thinking text 320 KiB (first 256, last 64), a title 1 KiB, a shell command 16 KiB, each path 4 KiB with \"and N more\"; a cut diff keeps its size; before version 1 is published (R32)" },
      { id: "the-item-joins-the-read-slice-export-at-one-revision", title: "The item joins the read slice export at one revision" },
      { id: "reserved-seams-sender-and-request-id", title: "`sender` on the user body and `request_id` on events, both empty in M3 (R50; V28's type cases)" },
    ],
    verificationChecks: ["V11","V12","V28"],
  },
  implementation: {
    closedIssues: [
      "item-types-with-the-body-split-by-owner",
      "tool-action-and-tool-state-types",
      "fallback-by-the-version-a-client-asked-for",
      "written-examples-for-the-first-day-cases",
      "sizes-for-cut-text-and-cut-diffs",
      "the-item-joins-the-read-slice-export-at-one-revision",
      "reserved-seams-sender-and-request-id",
    ],
    candidate: "1a28d28ae9550718d447a2f61859013272d36e1f",
    // PR #537 merged 2026-12-07 (merge commit 1a28d28ae9550718d447a2f61859013272d36e1f, 10/10 CI GREEN).
    // Sidekick provenance: Lead main/518b952e-98d8-4315-a58c-a22841f9525e (Gemini Neon), Implementer claude-local/af95d9b1-f1e8-4eb7-90b4-cffef028705b (Claude Opus high), Verifier codex-local/01a2506a-ae6c-7d50-92fd-f2572bd714a0 (OpenAI Sol high), Fresh Reviewer codex-local/01a25079-cd51-77a0-9ada-2f550e27ebb2 (OpenAI Sol high, PASS).
    evidence: [
      "../../evidence/2026-12-07-ss-del11/ss-del11-lead-acceptance.md",
      "../../evidence/2026-12-07-ss-del11/ss-del11-verifier-report.md",
      "../../evidence/2026-12-07-ss-del11/ss-del11-reviewer-report.md",
    ],
  },
  verification: {
    build: "1a28d28ae9550718d447a2f61859013272d36e1f",
    outcomes: {
      V11: {
        kind: "passed",
        observation: "Verified at PR #537 (merged 1a28d28ae, 10/10 CI GREEN): Independent Sol Verifier 01a2506a and Fresh Sol Reviewer 01a25079 PASS; BoundedText ({text, cut, fullBytes?}), FileDiff::Cut, ToolCall.omittedLocations, OversizedNotice, and session-read-contract-v1-r2 JSON Schema export verified end-to-end.",
        evidence: "../../evidence/2026-12-07-ss-del11/ss-del11-verifier-report.md",
      },
      V12: {
        kind: "passed",
        observation: "Verified through real SessionProjection and dedicated switchboard-session-read-version crate (R004 Host assembly-only compliant): client read-version fallback returns honest fallback items for older versions without dropping records.",
        evidence: "../../evidence/2026-12-07-ss-del11/ss-del11-verifier-report.md",
      },
      V28: {
        kind: "passed",
        observation: "Verified reserved M3 empty seams: UserBody::Message.sender and SessionEventRecord.request_id (plus formatVersion bounded to u32::MAX at session-read-contract-v1-r2) round-trip cleanly with zero Specta dependency.",
        evidence: "../../evidence/2026-12-07-ss-del11/ss-del11-verifier-report.md",
      },
    },
  },
});
