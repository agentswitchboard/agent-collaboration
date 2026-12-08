import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  kind: 'core',
  id: 'DEL-03',
  title: 'D99 Amendment — compiled keep-warm defaults, Central DB model overrides, and per-session on/off toggle',
  destination: {
    page: 'index.html',
    fragment: 'DEL-03',
  },
  scope: {
    needs: ['N1'],
    rules: ['R2'],
    designItems: ['M2'],
    issues: [
      {
        id: 'd99-compiled-defaults-and-refusal-removal',
        title: 'Set compiled defaults (Claude 55m/4h, Antigravity 25m/4h, Cursor/Codex off), remove Central Antigravity and Host Cursor/Antigravity cacheWarm refusals, and wire Host Antigravity/Cursor/4h fallback',
      },
      {
        id: 'd99-model-overrides-migration-0029',
        title: 'Add migration 0029 (keep_warm_model_overrides + keep_warm_session_toggles) and precedence session > machine(model) > machine > workspace(model) > workspace > org(model) > org > compiled default across Tokio and Cloudflare Workerd',
      },
      {
        id: 'd99-per-session-boolean-toggle-and-surfaces',
        title: 'Add SetSessionToggle / MCP keep_warm_toggle (non-OwnerSocket, caller-bound) / CLI keep-warm toggle on|off & --model, preserving inherited cadence and never enabling a policy disabled by Owner or compiled default',
      },
    ],
    verificationChecks: ['V2'],
  },
  implementation: {
    closedIssues: [
      'd99-compiled-defaults-and-refusal-removal',
      'd99-model-overrides-migration-0029',
      'd99-per-session-boolean-toggle-and-surfaces',
    ],
    candidate: '8ad4c7ae1c538d33d6009757b5f3ad04520cfd82',
  },
});
