import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  kind: 'core',
  id: 'DEL-17',
  title: 'Central admits a person and answers their calls: lookups, change records, create workspace',
  destination: {
    page: 'index.html',
    fragment: 'DEL-17',
  },
  scope: {
    rules: ['R5'],
    issues: [
      { id: 'person-link-admission-and-workspace-calls', title: 'Admit person WebSocket connections and serve workspace list, create, lookup, and change records' },
      { id: 'remove-machine-and-engine-repair-over-person-link', title: 'Serve machine removal and engine-repair operations over the person WebSocket' },
    ],
    verificationChecks: ['V4'],
  },
  implementation: {
    closedIssues: ['person-link-admission-and-workspace-calls'],
  },
});
