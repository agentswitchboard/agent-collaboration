import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  kind: 'core',
  id: 'DEL-23',
  title: 'Central-signed workspace-capability tickets and durable-cut D92 revocation sync for Router and daemon',
  destination: { page: 'index.html', fragment: 'DEL-23' },
  scope: {
    needs: ['U4', 'U9'],
    rules: ['R58'],
    issues: [
      {
        id: 'multi-fence-ticket-claims-offline-ed25519-verifier-and-wire-frames',
        title: 'Define multi-fence WorkspaceCapabilityTicketClaims (org/person revisions, workspace_auth_epoch, allowance_generation, <= 160 workspaces, inert M3 sessions), zero-fetch Ed25519 verifier, and revocation sync/push protocol frames',
      },
      {
        id: 'central-transactional-revocation-log-and-durable-cut-catchup',
        title: 'Issue intersected tickets and commit workspace_auth_epoch + central_revocation_log atomically across membership, join, allowance, and floor mutations with durable high-water-mark RevocationSyncReady catch-up on Tokio and Cloudflare',
      },
      {
        id: 'router-and-daemon-revocation-gate-and-dual-host-conformance',
        title: 'Wire Router Machine Link and Daemon person+machine SubscribeTicketAuthority receivers into fail-closed RevocationGate and prove workspace_capability_ticket_fences_and_reconnect_sync on Tokio and Cloudflare workerd',
      },
    ],
    verificationChecks: ['V22'],
  },
});
