// Decides from the recorded ACP frames whether the Router put a saved model and effort back after
// a load. The inspect readback alone cannot: Antigravity returns every loaded Session to
// gemini-4-neon with high effort, so a Router that forgot the model still reads back Neon, and
// one that only repeats what was saved reads back both. Only the setter frames show the act.
import { z } from "zod";
import type { WireEntry } from "../../providers/acp/session-control-stdio-gate.ts";

/** The ACP categories the agent files its two options under (agentclientprotocol v1). */
const RESTORED = ["model", "thought_level"] as const;
type RestoredCategory = (typeof RESTORED)[number];

export interface SavedSelection {
  readonly model: string;
  readonly effort: string;
}

export type RestoredSelection =
  | {
      readonly kind: "reapplied";
      readonly load: number;
      /** What the load reply itself reported, before any setter. */
      readonly loadedModel: string;
      readonly loadedEffort: string;
      readonly modelSet: number;
      readonly effortSet: number;
    }
  | { readonly kind: "problem"; readonly reason: string };

const optionsSchema = z.looseObject({
  configOptions: z.array(
    z.looseObject({
      id: z.string(),
      category: z.string().optional(),
      currentValue: z.unknown(),
    }),
  ),
});
type Options = z.infer<typeof optionsSchema>["configOptions"];

const problem = (reason: string): RestoredSelection => ({ kind: "problem", reason });

function options(raw: unknown): Options | undefined {
  const parsed = optionsSchema.safeParse(raw);
  return parsed.success ? parsed.data.configOptions : undefined;
}

function only(list: Options, category: RestoredCategory): Options[number] | undefined {
  const matching = list.filter((option) => option.category === category);
  return matching.length === 1 ? matching[0] : undefined;
}

/** The value the agent last reported for a category, from a setter reply or its own update. */
function lastReported(
  wire: readonly WireEntry[],
  after: number,
  category: RestoredCategory,
): unknown {
  return wire
    .filter((entry) => entry.sequence > after && entry.direction === "agentToHost")
    .flatMap((entry) => {
      const raw =
        entry.method === "session/update" ? entry.frame?.params?.update : entry.frame?.result;
      const option = only(options(raw) ?? [], category);
      return option === undefined ? [] : [option.currentValue];
    })
    .at(-1);
}

/**
 * Reads one Host lifetime's frames for one Session: a single successful load, then a confirmed
 * model setter, then a confirmed effort setter, all before the next prompt. The order matters
 * because choosing a model can reset the effort.
 */
export function restoredSelection(
  allWire: readonly WireEntry[],
  sessionId: string,
  saved: SavedSelection,
): RestoredSelection {
  const wire = allWire.filter(
    (entry) => entry.sessionId === sessionId && entry.disposition === "forwarded",
  );
  const loads = wire.filter(
    (entry) => entry.direction === "hostToAgent" && entry.method === "session/load",
  );
  const load = loads.length === 1 ? loads[0] : undefined;
  if (load === undefined) return problem(`the Session was loaded ${loads.length} times, not once`);
  const loaded = wire.find((entry) => isReply(entry, load));
  if (loaded?.frame?.result === undefined || loaded.frame.error !== undefined)
    return problem("the load has no successful reply");
  const reported = options(loaded.frame.result);
  const model = only(reported ?? [], "model");
  const effort = only(reported ?? [], "thought_level");
  if (typeof model?.currentValue !== "string" || typeof effort?.currentValue !== "string")
    return problem("the load reply reports no unique model and effort option");

  const nextPrompt = wire.find(
    (entry) =>
      entry.direction === "hostToAgent" &&
      entry.method === "session/prompt" &&
      entry.sequence > loaded.sequence,
  );
  const beforePrompt = wire.filter(
    (entry) => nextPrompt === undefined || entry.sequence < nextPrompt.sequence,
  );
  const sets: number[] = [];
  for (const [category, optionId, value] of [
    ["model", model.id, saved.model],
    ["thought_level", effort.id, saved.effort],
  ] as const) {
    const requests = beforePrompt.filter(
      (entry) =>
        entry.sequence > loaded.sequence &&
        entry.direction === "hostToAgent" &&
        entry.method === "session/set_config_option" &&
        entry.frame?.params?.configId === optionId,
    );
    const last = requests.at(-1);
    if (last === undefined)
      return problem(
        `no ${optionId} setter reached the agent between the load and the next prompt`,
      );
    if (last.frame?.params?.["value"] !== value)
      return problem(`the last ${optionId} setter did not carry the saved value ${value}`);
    const reply = beforePrompt.find((entry) => isReply(entry, last));
    if (reply?.frame?.result === undefined || reply.frame.error !== undefined)
      return problem(`the agent did not accept the ${optionId} setter before the next prompt`);
    if (lastReported(beforePrompt, last.sequence, category) !== value)
      return problem(`the agent did not end on ${optionId} ${value}`);
    sets.push(last.sequence);
  }
  const [modelSet, effortSet] = sets;
  if (modelSet === undefined || effortSet === undefined) throw new Error("two setters expected");
  if (modelSet > effortSet)
    return problem("the model was set after the effort, which can reset the effort");
  return {
    kind: "reapplied",
    load: load.sequence,
    loadedModel: model.currentValue,
    loadedEffort: effort.currentValue,
    modelSet,
    effortSet,
  };
}

function isReply(entry: WireEntry, request: WireEntry): boolean {
  return (
    entry.direction === "agentToHost" &&
    entry.sequence > request.sequence &&
    entry.method === request.method &&
    entry.frame !== null &&
    entry.frame.method === undefined &&
    entry.frame.id != null &&
    entry.frame.id === request.frame?.id
  );
}
