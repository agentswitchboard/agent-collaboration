import { isAbsolute } from "node:path";
import { z } from "zod";
import { commitSchema, personRowSchema } from "../release/release-schemas.ts";
import { featureNameSchema } from "../observations/features/report.ts";

/** The first line of a preview's own folder. Nothing without it is ever removed. */
export const stateSentinelName = "preview-state-v1";
/** Marks a lasting account root. `preview-router-host` looks for the same name. */
export const accountsSentinelName = "preview-accounts-root-v1";
/** Ports of the installed, the debug and the older Router. A preview never listens or dials there. */
export const protectedPorts: readonly number[] = [8787, 8788, 18787, 18788, 19741, 19742, 19743];

const absolutePath = z.string().refine(isAbsolute, "absolute path required");
const digest = z.string().regex(/^[0-9a-f]{128}$/u);
export const port = z
  .int()
  .min(1)
  .max(65535)
  .refine((value) => !protectedPorts.includes(value), "a protected port");
const uuid = z.uuidv7();

/** One process and the two facts that tell it from a later one with the same number. */
export const processRecordSchema = z.strictObject({
  role: z.string().min(1),
  pid: z.int().positive(),
  startedAt: z.string().min(1),
  command: z.string().min(1),
});
export type ProcessRecord = z.infer<typeof processRecordSchema>;

export const productionSnapshotSchema = z.strictObject({
  routers: z.array(processRecordSchema),
  listeners: z.array(z.strictObject({ port: z.int(), pid: z.int().positive() })),
  launchAgents: z.array(z.strictObject({ name: z.string(), sha512: digest })),
});
export type ProductionSnapshot = z.infer<typeof productionSnapshotSchema>;

const checkoutSchema = z.strictObject({
  directory: absolutePath,
  commit: commitSchema,
  dirty: z.boolean(),
  /** Why the running files may differ from the commit, beside uncommitted changes. */
  note: z.string().optional(),
});
export type Checkout = z.infer<typeof checkoutSchema>;
export const checkoutsSchema = z.strictObject({
  router: checkoutSchema,
  website: checkoutSchema,
  tui: checkoutSchema.optional(),
});
export type Checkouts = z.infer<typeof checkoutsSchema>;

const binarySchema = z.strictObject({ path: absolutePath, sha512: digest });
export type Binary = z.infer<typeof binarySchema>;
const routerBinariesSchema = z.strictObject({
  codexRouter: binarySchema,
  agentCollaboration: binarySchema,
  /** The Host that runs; `build-receipt.json` names this one for the same reason. */
  previewRouterHost: binarySchema,
});
export type RouterBinaries = z.infer<typeof routerBinariesSchema>;

export const macNameSchema = z.enum(["mac-a", "mac-b"]);
export type MacName = z.infer<typeof macNameSchema>;
/** Which accounts a Mac has: none (Mode A), or those signed in to its lasting root (Mode B). */
export const macAccountsSchema = z.discriminatedUnion("kind", [
  z.strictObject({ kind: z.literal("none") }),
  z.strictObject({ kind: z.literal("lasting"), root: absolutePath }),
]);
export type MacAccounts = z.infer<typeof macAccountsSchema>;

export const macAddressSchema = z.strictObject({
  name: macNameSchema,
  label: z.string().min(1),
  accounts: macAccountsSchema,
  machineId: uuid,
  serviceId: z.string().min(1),
  proxyPort: port,
  codexProxy: z.strictObject({ port, tokenFile: absolutePath }).optional(),
  mcpPort: port,
  routerRoot: absolutePath,
  home: absolutePath,
  codexHome: absolutePath,
  serviceDirectory: absolutePath,
  folder: absolutePath,
});
export type MacAddress = z.infer<typeof macAddressSchema>;

export const tuiAddressSchema = z.strictObject({
  gatewaySocket: absolutePath,
  uiHome: absolutePath,
  launchCommand: z.string().min(1),
  binaries: z.record(z.string(), binarySchema),
});
export type TuiAddress = z.infer<typeof tuiAddressSchema>;

export const addressesSchema = z.strictObject({
  centralOrigin: z.url(),
  centralLinkOrigin: z.url(),
  signInOrigin: z.url(),
  organizationId: uuid,
  ownerPersonId: uuid,
  workspaceId: uuid,
  areaId: z.string().min(1),
  callerSessionId: uuid,
  otherCallerSessionId: uuid.optional(),
  liveCodex: z.boolean().optional(),
  liveClaude: z.boolean().optional(),
  liveAntigravity: z.boolean().optional(),
  macs: z.tuple([macAddressSchema, macAddressSchema]),
  tui: tuiAddressSchema.optional(),
});
export type Addresses = z.infer<typeof addressesSchema>;

export const isolationProofSchema = z.strictObject({
  /** Files that hold tool addresses, all read and none naming a production port. */
  scannedConfigurations: z.array(absolutePath).min(1),
  /** Preview processes and their children that were alive when connections were listed. */
  inspectedProcesses: z.array(z.int().positive()).min(1),
  connectionsToProduction: z.array(z.string()),
});
export type IsolationProof = z.infer<typeof isolationProofSchema>;

const stateBase = {
  schemaVersion: z.literal(1),
  stateDirectory: absolutePath,
  centralRoot: absolutePath.optional(),
  startedAt: z.iso.datetime(),
  production: productionSnapshotSchema,
  processes: z.array(processRecordSchema),
  ports: z.array(port),
  checkouts: checkoutsSchema,
  binaries: routerBinariesSchema,
};
/** Written after every spawn, so an interrupted `up` can still be taken down. */
export const previewStateSchema = z.discriminatedUnion("phase", [
  z.strictObject({ ...stateBase, phase: z.literal("starting") }),
  z.strictObject({
    ...stateBase,
    phase: z.literal("ready"),
    readyAt: z.iso.datetime(),
    addresses: addressesSchema,
    isolation: isolationProofSchema,
  }),
]);
export type PreviewState = z.infer<typeof previewStateSchema>;
export type ReadyState = Extract<PreviewState, { phase: "ready" }>;

export const teardownReceiptSchema = z.strictObject({
  stopped: z.array(processRecordSchema),
  /** Recorded numbers that now belong to nobody or to somebody else; they got no signal. */
  leftAlone: z.array(processRecordSchema),
  stillRunning: z.array(processRecordSchema),
  openPorts: z.array(z.int()),
  productionUnchanged: z.boolean(),
  productionChanges: z.array(z.string()),
  stateRemoved: z.boolean(),
});
export type TeardownReceipt = z.infer<typeof teardownReceiptSchema>;

/** `preview-router-host` writes these; `launcher_event_test.rs` keeps the names. */
export const launcherEventSchema = z.discriminatedUnion("event", [
  z.strictObject({
    event: z.literal("deviceCode"),
    userCode: z.string().min(1),
    verificationLink: z.url(),
    machineId: uuid,
  }),
  z.strictObject({
    event: z.literal("ready"),
    machineId: uuid,
    serviceId: z.string().min(1),
    mcpPort: port,
    routerPort: port,
    childPids: z.array(z.int().positive()),
  }),
]);
export type LauncherEvent = z.infer<typeof launcherEventSchema>;

const status = z.enum(["passed", "failed", "notRun"]);
const featureRow = {
  subject: z.string().min(1),
  check: z.string().min(1),
  status,
  observed: z.string(),
};
export const previewRowSchema = z.union([
  z.strictObject({ feature: featureNameSchema, ...featureRow }),
  z.strictObject({ feature: z.literal("live"), ...featureRow, durationMs: z.number().optional() }),
  personRowSchema,
]);
export type PreviewRow = z.infer<typeof previewRowSchema>;

/** One step of the walk through the app. A picture is evidence only when it shows something. */
export const walkRowSchema = z
  .strictObject({
    step: z.int().positive(),
    title: z.string().min(1),
    status,
    observed: z.string().min(1),
    picture: z.enum(["shown", "blank"]).optional(),
    lastScreen: z.string().optional(),
    seconds: z.number().nonnegative().optional(),
  })
  .refine((row) => row.picture !== "blank" || row.status === "failed", {
    path: ["status"],
    message: "a blank picture fails its row",
  });
export type WalkRow = z.infer<typeof walkRowSchema>;
export const walkReportSchema = z.strictObject({
  startToChatListSeconds: z.number().nonnegative().nullable(),
  chatSwitchRoundtripSeconds: z.number().nonnegative().nullable(),
  rows: z.array(walkRowSchema).min(1),
});
export type WalkReport = z.infer<typeof walkReportSchema>;

export const previewReportSchema = z.strictObject({
  schemaVersion: z.literal(1),
  commits: checkoutsSchema,
  counts: z.strictObject({ passed: z.int(), failed: z.int(), notRun: z.int() }),
  missingRequired: z.array(z.string()).default([]),
  failedRows: z.array(
    z.strictObject({ row: z.string(), observed: z.string(), lastScreen: z.string().optional() }),
  ),
  times: z.strictObject({
    up_s: z.number(),
    total_s: z.number(),
    claude_prompt_s: z.number().nullable(),
    antigravity_prompt_s: z.number().nullable(),
    start_to_chat_list_s: z.number().nullable(),
    chat_switch_roundtrip_s: z.number().nullable(),
  }),
  createdAt: z.iso.datetime(),
  addresses: addressesSchema,
  isolation: isolationProofSchema,
  rows: z.array(previewRowSchema),
  walk: z.array(walkRowSchema),
  teardown: teardownReceiptSchema.optional(),
});
export type PreviewReport = z.infer<typeof previewReportSchema>;
