import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  id: 'DEL-05',
  title: 'Driving a session from the TUI over the link: prompt, steer, queue, interrupt (M4)',
  destination: {
    page: '../2026-11-session-stream/m3-m4-deliverables.html',
    fragment: 'd-g05',
  },
  scope: {
    needs: ['N8'],
    rules: ['R42', 'R43', 'R44', 'R45', 'R46', 'R47', 'R48', 'R49', 'R50', 'R56', 'R57', 'R58', 'R59'],
    designItems: ['M15', 'M17'],
    issues: [
      { id: 'request-saved-before-send-and-sent-once', title: 'Make one request id per action, save it with the TUI\'s own id and the text before sending, send it once, and after a drop ask what happened' },
      { id: 'command-machine-built', title: 'Build the gateway\'s command machine, specified in M3, with its Hegel test, on the reserved command stream, with interrupt and status in rank 1' },
      { id: 'shim-write-adapter-answers-the-tui', title: 'Answer the TUI\'s prompt, queue and interrupt calls within the bound and honestly, echo under the sending screen\'s id, and show through our plugin the refusals the TUI cannot show' },
      { id: 'enter-and-escape-through-our-plugin', title: 'Send the TUI\'s own Enter to the Router as \'auto\' (D20, send now); count the two presses of the interrupt key in our plugin and send the stop for that exact turn' },
      { id: 'rename-fork-rewind-and-dangerous-commands', title: 'Answer the TUI\'s rename and fork routes as the Router decides, built by session-stream DEL-15, which these routes wait on; refuse undo, redo and revert with a notice (D28: rewind is later); refuse every dangerous command with a notice on every entry' },
      { id: 'prompt-in-pieces-begin-pieces-finalize', title: 'Send a prompt over the inline bound as begin, pieces of at most 16 KiB and finalize from the shim\'s own spool, answering the TUI only when the Router\'s receipt is flushed (D18)' },
      { id: 'what-fits-checked-before-sending', title: 'Check what fits before sending: what the TUI produced, the agent\'s proven bound, memory reserved on each side, disk on the session\'s Mac and the waiting list; refuse with the reason, never cut' },
      { id: 'long-upload-asked-progress-cancel', title: 'Ask before an upload longer than the call bound, then show progress and a cancel; a stop cancels the session\'s unadmitted stages' },
      { id: 'agent-size-bounds-measured', title: 'Measure each agent\'s proven size bound per version and record it' },
    ],
    verificationChecks: ['V16', 'V18', 'V19'],
  },
  kind: 'core',
});
