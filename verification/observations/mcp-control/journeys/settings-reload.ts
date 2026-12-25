// Settings reload (V10 case 2). One Host creates a Session on a declared model and effort and
// answers one prompt; a second Host loads it, and the Router must put both back without the
// caller asking. The agent resets every loaded Session to its own defaults, so the setter frames
// decide and the readback confirms (restored-selection-oracle.ts).
// Run it with restart.phase seed, restart the owning Host, then run it with reopen.
import { readFileSync, statSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { z } from "zod";
import { sessionRefSchema, type SessionRef } from "../observations/observation-models.ts";
import {
  restoredSelection,
  type SavedSelection,
} from "../observations/restored-selection-oracle.ts";
import {
  closeSession,
  createSession,
  requireModelAfterRestore,
  type CaseInputs,
  type CaseResult,
} from "./journey-cases.ts";
import { record } from "./journey-steps.ts";
import {
  completePrompt,
  control,
  inspect,
  negotiated,
  notOffered,
  observed,
  reattach,
  wireEntries,
} from "./session-control-steps.ts";

const NAME = "settingsReload";
const seedRecordSchema = z.strictObject({
  sourceHead: z.string(),
  serviceDirectory: z.string(),
  storeIdentity: z.string(),
  epoch: z.string(),
  target: sessionRefSchema,
  selection: z.strictObject({ model: z.string(), effort: z.string() }),
});

function declaredSelection(inputs: CaseInputs): SavedSelection {
  const { peer } = inputs.plan;
  if (peer.kind !== "provider" || peer.selection.effort === undefined)
    throw new Error("the settings reload needs a declared model and effort");
  return { model: peer.selection.model, effort: peer.selection.effort };
}

/** The same promise without a restart: this Host closes the Session, loads it and prompts it. */
async function closeAndLoad(
  inputs: CaseInputs,
  target: SessionRef,
  selection: SavedSelection,
): Promise<string | null> {
  await closeSession(inputs, target, "settings-close");
  if ((await inspect(inputs, "settings-closed", target)).state !== "closed")
    throw new Error("the Session did not read back as closed");
  const closedAt = wireEntries(inputs).length;
  await reattach(inputs, "settings-load-again", target);
  const restored = restoredSelection(
    wireEntries(inputs).slice(closedAt),
    target.sessionId,
    selection,
  );
  record(inputs.context, { step: "settings-restored-again", target, selection, restored });
  if (restored.kind === "problem") return `after a close on the same Host: ${restored.reason}`;
  await requireModelAfterRestore(inputs, target, "settings-restored-again");
  await completePrompt(inputs, "settings-prompt-after-close", target);
  return null;
}

export async function settingsReloadCase(inputs: CaseInputs): Promise<CaseResult> {
  const lifetime = control(inputs).restart;
  if (lifetime === undefined) throw new Error("the settings reload needs a declared lifetime");
  if (!(await negotiated(inputs)).load) return notOffered(NAME, "session/load");
  const database = statSync(join(inputs.plan.serviceDirectory, "provider-operations.sqlite"), {
    bigint: true,
  });
  const storeIdentity = `${database.dev}:${database.ino}`;
  const selection = declaredSelection(inputs);
  if (lifetime.phase === "seed") {
    const target = await createSession(inputs, "settings-create", control(inputs).savedMode);
    // The model guard inside this step reads back both settings before the prompt is sent.
    await completePrompt(inputs, "settings-first-prompt", target);
    const kept: z.infer<typeof seedRecordSchema> = {
      sourceHead: inputs.plan.sourceHead,
      serviceDirectory: inputs.plan.serviceDirectory,
      storeIdentity,
      epoch: inputs.plan.expectedServiceEpoch,
      target,
      selection,
    };
    writeFileSync(lifetime.record, `${JSON.stringify(kept)}\n`, { flag: "wx", mode: 0o600 });
    return {
      name: NAME,
      target,
      verdict: { kind: "prepared", detail: "answered one prompt on the declared model and effort" },
    };
  }

  const kept = seedRecordSchema.parse(JSON.parse(readFileSync(lifetime.record, "utf8")));
  if (
    kept.sourceHead !== inputs.plan.sourceHead ||
    kept.serviceDirectory !== inputs.plan.serviceDirectory ||
    kept.storeIdentity !== storeIdentity ||
    kept.epoch === inputs.plan.expectedServiceEpoch ||
    kept.target.endpoint.serviceId !== inputs.plan.expectedServiceId ||
    kept.target.endpoint.endpointId !== inputs.plan.endpointId ||
    kept.selection.model !== selection.model ||
    kept.selection.effort !== selection.effort
  )
    throw new Error("the reload must reopen the seeded store, Session and selection in a new Host");
  const { target } = kept;
  inputs.knownTargets.push(target);
  if ((await inspect(inputs, "settings-unloaded", target)).state !== "unloaded")
    throw new Error("the new Host did not start with the saved Session unloaded");
  await reattach(inputs, "settings-load", target);
  const restored = restoredSelection(wireEntries(inputs), target.sessionId, selection);
  record(inputs.context, { step: "settings-restored", target, selection, restored });
  if (restored.kind === "problem")
    return { name: NAME, target, verdict: { kind: "failed", reason: restored.reason } };
  await requireModelAfterRestore(inputs, target, "settings-restored");
  await completePrompt(inputs, "settings-prompt-after-load", target);
  if (control(inputs).closeAndLoad === true) {
    const problem = await closeAndLoad(inputs, target, selection);
    if (problem !== null)
      return { name: NAME, target, verdict: { kind: "failed", reason: problem } };
  }
  return observed(
    NAME,
    target,
    `the Router set ${selection.model} and then ${selection.effort} again after a load that reported ${restored.loadedModel} and ${restored.loadedEffort}`,
  );
}
