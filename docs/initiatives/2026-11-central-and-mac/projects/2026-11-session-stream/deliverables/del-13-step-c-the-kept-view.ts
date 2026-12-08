import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  kind: 'core',
  id: "DEL-13",
  title: "C · The session log: every event saved once, with the view and the search derived from it",
  destination: { page: 'm3-m4-deliverables.html', fragment: 'd-ss13' },
  scope: {
    needs: ["U2","U5","U9","U10","U11"],
    rules: ["R34","R35","R36","R40","R41","R46","R47","R48","R49","R50"],
    designItems: ["M18"],
    issues: [
      { id: "event-log-tables-drawn-with-the-owner", title: "The event log's tables, the view and the search drawn with the owner in the program design" },
      { id: "one-save-holds-the-event-its-view-row-and-its-search-entry", title: "One save holds the event, its view row and its search entry" },
      { id: "save-cost-measured-on-the-real-database", title: "Save cost measured on the real database with real items from every agent kind (A12)" },
      { id: "a-restart-closes-open-turns-and-items", title: "A restart closes open turns and items as interrupted" },
      { id: "a-load-refills-from-the-first-interrupted-turn", title: "A load refills from the first interrupted turn; when the replay does not line up, nothing is refilled and those turns stay interrupted (A13, R40)" },
      { id: "every-event-names-its-version-and-encoding", title: "Every event names its format version and body encoding" },
      { id: "search-over-finished-items", title: "Search over finished items, by whose words they were" },
      { id: "text-in-progress-saved-at-intervals", title: "Text in progress saved in the log's in-progress row at the cadence in A14, with how old it gets measured, not promised (R46)" },
    ],
    verificationChecks: ["V21","V24","V25","V26","V28","V34","V35","V37"],
  },
});
