import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  kind: 'core',
  id: 'DEL-16',
  title: "F · The real journey: a person drives a session from the TUI",
  destination: { page: 'm3-m4-deliverables.html', fragment: 'd-ss16' },
  scope: {
    needs: ['U12', 'U13', 'U14'],
    rules: ['R60', 'R61', 'R62', 'R63', 'R64', 'R65', 'R66', 'R67', 'R68', 'R69', 'R70', 'R71', 'R72', 'R73', 'R74', 'R75', 'R76'],
    designItems: [],
    issues: [
      { id: 'the-eight-steps-on-two-macs', title: 'The eight steps of the M4 page on two Macs, with Claude through ACP, Cursor and Antigravity (V33)' },
      { id: 'rename-fork-and-rewind-on-three-agents', title: 'Rename and fork from the TUI on the three agents, or refused with the reason; undo, redo and revert refused with a notice (R75, R76, V38)' },
    ],
    verificationChecks: ['V33', 'V38'],
  },
});
