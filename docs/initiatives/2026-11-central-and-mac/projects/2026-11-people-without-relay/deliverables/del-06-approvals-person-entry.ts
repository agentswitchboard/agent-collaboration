import { defineDeliverable } from '../design-sdk.generated.ts';

// Historical/interim Sign-in WebSocket upgrade forwarder merged at 79d4b4a79326d933ac61a02604d9adf8421019b3
// (all 4 original issues closed: person-link-route-authenticates-browser-session-or-cli-token,
// mint-short-person-link-token-without-key-binding, forward-upgrade-over-central-link-with-credentials-replaced,
// central-person-link-audience-configuration).
// Superseded 28 November 2026 by owner ruling people-without-relay/D1 retiring auth-service client routing
// in favor of direct person WebSocket connections to Central; awaits Demistify P0 `kind: 'withdrawn'`.
export default defineDeliverable({
  kind: 'later',
  id: 'DEL-06',
  title: 'Historical/interim Sign-in forward route (79d4b4a79; superseded by direct person WebSocket under D1)',
});
