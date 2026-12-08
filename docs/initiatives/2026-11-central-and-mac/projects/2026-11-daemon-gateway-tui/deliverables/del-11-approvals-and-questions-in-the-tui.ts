import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  id: 'DEL-11',
  title: 'Approvals and questions in the TUI, answered through Central',
  destination: {
    page: '../2026-11-session-stream/m3-m4-deliverables.html',
    fragment: 'd-g11',
  },
  scope: {
    needs: ['N9'],
    rules: ['R51'],
    designItems: ['M16'],
    issues: [
      { id: 'approval-and-question-prompts-from-central', title: 'Fill the TUI\'s approval and question prompts from Central\'s list for this session and person, offering only choices whose real effect the agent\'s adapter states' },
      { id: 'answers-to-central-as-the-person', title: 'Send each answer to Central as the person over the app\'s connection, never over the link, and tell the person when another client answered first' },
      { id: 'auto-accept-off', title: 'Keep the TUI\'s auto-accept off and not offered in our build' },
    ],
    verificationChecks: ['V17'],
  },
  kind: 'core',
});
