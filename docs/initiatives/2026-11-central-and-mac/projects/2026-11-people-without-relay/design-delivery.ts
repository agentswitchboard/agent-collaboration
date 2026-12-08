import design from './design.ts';
import { defineDelivery } from './design-sdk.generated.ts';
import generatedTypesCut from './deliverables/del-16-generated-types-cut-to-internal-calls.ts';
import approvalsPersonEntry from './deliverables/del-06-approvals-person-entry.ts';
import d09 from './deliverables/del-09-person-websocket.ts';
import centralAdmitsAPersonAnd from './deliverables/del-17-central-admits-a-person-and-answers.ts';
import aCommandLineClientFor from './deliverables/del-18-a-command-line-client-for-a.ts';
import signInSPagesUse from './deliverables/del-19-sign-in-s-pages-use-the.ts';
import centralTellsSignInWhen from './deliverables/del-20-central-tells-sign-in-when-a.ts';
import listMachinesAndWorkspaceAllowance from './deliverables/del-21-list-organization-machines-and-workspace-allowance.ts';
import workersOtelTraces from './deliverables/del-22-workers-otel-traces-and-signin-tracer.ts';
import allPagesPerfLoop from './deliverables/del-23-all-pages-performance-verification-loop.ts';
import routeBundleSplittingAndWsPreboot from './deliverables/del-24-route-bundle-splitting-and-ws-preboot.ts';

export default defineDelivery(design, [
  // The generated types for a person's operations are deleted only after each
  // operation is served on the person's own connection and its callers have
  // moved (DEL-17 central answers, DEL-18 the command-line client, DEL-19
  // sign-in's pages, DEL-20 the removal notice). Deleting them earlier breaks
  // sign-in, so this is not ready until those are done.
  { deliverable: generatedTypesCut, blockedBy: ['central-foundation/DEL-07', 'DEL-17', 'DEL-18', 'DEL-19', 'DEL-20'] },
  // Historical/interim merged Sign-in forwarder (79d4b4a79); retired under D1 (28 Nov) and awaits Demistify P0 `kind: 'withdrawn'`.
  { deliverable: approvalsPersonEntry },
  { deliverable: d09, blockedBy: ['central-foundation/DEL-01', 'central-foundation/DEL-17'] },
  { deliverable: centralAdmitsAPersonAnd, blockedBy: ['DEL-09'] },
  { deliverable: aCommandLineClientFor, blockedBy: ['DEL-17'] },
  { deliverable: signInSPagesUse, blockedBy: ['DEL-17'] },
  { deliverable: centralTellsSignInWhen, blockedBy: ['central-foundation/DEL-17'] },
  { deliverable: listMachinesAndWorkspaceAllowance, blockedBy: ['DEL-17'] },
  { deliverable: workersOtelTraces, blockedBy: ['DEL-19'] },
  { deliverable: allPagesPerfLoop, blockedBy: ['DEL-19'] },
  { deliverable: routeBundleSplittingAndWsPreboot, blockedBy: ['DEL-23'] },
], { lead: "mac-lead" });
