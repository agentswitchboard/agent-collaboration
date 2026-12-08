import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  kind: 'core',
  id: 'DEL-22',
  title: 'A signed-in person lists readable sessions from Central with workspace/allowance scoping and title filter',
  destination: { page: 'index.html', fragment: 'DEL-22' },
  scope: {
    needs: ['U2', 'U10', 'U11'],
    rules: ['R57'],
    issues: [
      {
        id: 'd123-permissions-and-ordered-title-projection',
        title: 'Add D123 ReadSessions/DriveSessions permissions, additive session title + attachment-scoped title_seq migration, and authenticated restart/move-safe title projection from Router to Central',
      },
      {
        id: 'person-session-list-query-and-byte-bounded-keyset-paging',
        title: 'Serve ListPersonSessions over Person Link intersecting active workspace_members (ReadSessions) and active login_machine_allowances with title filter, full-frame byte-bounded keyset pagination, and zero unauthorized leak',
      },
      {
        id: 'dual-host-tokio-workerd-person-session-list-conformance',
        title: 'Prove person_session_list_parity_and_revocation on both Tokio and Cloudflare workerd real Person WS sockets',
      },
    ],
    verificationChecks: ['V21'],
  },
});
