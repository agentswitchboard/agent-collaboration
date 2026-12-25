// What a plan must declare before the journeys for an agent that steers by a second prompt and
// resets its settings on load, which today is Antigravity (V10). Checked before any effect.
import type { ControlCase, ControlPlan } from "./control-plan.ts";

const CASES: ReadonlySet<ControlCase> = new Set([
  "settingsReload",
  "concurrentSteer",
  "idleSteer",
  "routerMcpReach",
]);

/** The effort Antigravity gives every loaded Session, so reading it back proves nothing. */
export const EFFORT_AFTER_LOAD = "high";

export function concurrentSteerAgentProblem(plan: ControlPlan): string | null {
  if (!plan.cases.some((name) => CASES.has(name))) return null;
  const claudeReload = plan.endpointId === "claude-local" && plan.cases[0] === "settingsReload";
  if ((plan.endpointId !== "antigravity-local" && !claudeReload) || plan.peer.kind !== "provider")
    return "this journey drives the real Antigravity endpoint";
  const { selection } = plan.peer;
  if (selection.effort === undefined || !selection.selectOnCreate || !selection.selectOnRestore)
    return "this journey declares a model and an effort, chosen on create and kept on restore";
  if (!plan.cases.includes("settingsReload")) return null;
  if (selection.effort === EFFORT_AFTER_LOAD)
    return `the agent itself returns to ${EFFORT_AFTER_LOAD} effort on load, so declare another`;
  return plan.sessionControl?.restore === "load" ? null : "the settings reload restores by load";
}
