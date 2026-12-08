import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  kind: 'core',
  id: 'DEL-15',
  title: "E · Commands under the one session name: prompt, steer, queue, interrupt",
  destination: { page: 'm3-m4-deliverables.html', fragment: 'd-ss15' },
  scope: {
    needs: ['U9', 'U12', 'U13', 'U14'],
    rules: ['R60', 'R61', 'R62', 'R63', 'R64', 'R65', 'R66', 'R67', 'R68', 'R69', 'R70', 'R71', 'R72', 'R73', 'R74', 'R75', 'R76', 'R78', 'R79', 'R80'],
    designItems: ['M19', 'M21'],
    issues: [
      { id: 'the-receipt-saved-before-acting', title: 'The receipt, saved before any effect, and the claim before the prompt is handed on (R60, R61)' },
      { id: 'the-queue-saved-with-its-receipt', title: 'The queue, saved with its receipts, and changes that name the entry (R66, R67, R72)' },
      { id: 'enter-sent-as-auto', title: 'The TUI\'s Enter is sent as \'auto\' (R74): start if idle, steer the running turn; explicit start and explicit steer (R64, R65) remain as the Router\'s other two verbs for other callers' },
      { id: 'interrupt-a-named-turn', title: 'Interrupt a named turn, with no next turn until the stop is settled (R68)' },
      { id: 'what-happened-to-request-x', title: '"What happened to request X": an honest answer from the receipt events in the log, and asking never acts (R62, R63, R71)' },
      { id: 'rename-and-fork-in-the-router', title: 'Rename and fork as Router commands: a title event and its retried copy to Central, and a fork through the named port with its registration (R75, R76, M21, V39)' },
    ],
    verificationChecks: ['V29', 'V30', 'V31', 'V32', 'V36', 'V39'],
  },
});
