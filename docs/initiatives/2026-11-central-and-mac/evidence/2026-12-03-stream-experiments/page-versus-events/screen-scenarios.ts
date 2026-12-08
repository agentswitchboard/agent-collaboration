// Writes scenario files for the 2026-12-03 screen-events harness (tmp/2026-12-03-screen-events/experiment.ts),
// so the same pages and events can be looked at on the real drawn screen.
//   bun screen-scenarios.ts <scratch dir with part0-base.json, part0-rich.json, part1.json> <scenario out dir>
import { mkdirSync } from "node:fs";
import { join } from "node:path";
const [dir, outDir] = process.argv.slice(2);
mkdirSync(outDir!, { recursive: true });
type Fixture = { sessionID: string; steps: { label: string }[]; eventsByCut: unknown[][]; cuts: { page: unknown[] }[] };
const load = async (name: string) => JSON.parse(await Bun.file(join(dir!, name)).text()) as Fixture;
const write = (name: string, fixture: Fixture, cut: number, captures: Record<number, string>, active = false) => {
  const n = fixture.eventsByCut.length;
  const steps: unknown[] = [];
  if (captures[cut]) steps.push({ capture: captures[cut] });
  for (let step = cut; step < n; step++) {
    for (const event of fixture.eventsByCut[step]!) steps.push({ event, raw: true });
    if (captures[step + 1]) steps.push({ capture: captures[step + 1] });
  }
  steps.push({ capture: "final" });
  return Bun.write(
    join(outDir!, `${name}.json`),
    // `active` makes the harness answer GET /api/session/active with this session, which is how a client that
    // opens mid-turn learns the session is running (V/client/src/solid/data.ts:743-760). It is not part of the page.
    JSON.stringify({ name, sessionID: fixture.sessionID, title: "agreement", pace: 80, messages: fixture.cuts[cut]!.page, ...(active ? { active: { [fixture.sessionID]: {} } } : {}), steps }, null, 1),
  );
};
const base = await load("part0-base.json");
const rich = await load("part0-rich.json");
const ours = await load("part1.json");
const at = (fixture: Fixture, label: string) => fixture.steps.findIndex((step) => step.label === label) + 1;
const mid = at(base, "text 1 delta 3");
const running = at(base, "tool 1 progress");
await write("base-P", base, base.eventsByCut.length, {});
await write("base-E", base, 0, { [mid]: "mid-text", [running]: "tool-running" });
await write("base-C-midtext", base, at(base, "text 1 delta 2"), { [mid]: "mid-text" });
await write("base-C-toolrunning", base, running, { [running]: "tool-running" });
// Screen-only variant: the same turn with text block 1 sent as three paragraphs, because the screen draws
// streamed text a finished block at a time. The page at the cut is the projector's own (deltas are not
// projected, so the page does not depend on the delta text).
const lines = ["a0000001z\n\n", "a0000002z\n\n", "a0000003z\n\n"];
const multi: Fixture = JSON.parse(JSON.stringify(base));
["text 1 delta 1", "text 1 delta 2", "text 1 delta 3"].forEach((label, i) => ((multi.eventsByCut[at(base, label) - 1]![0] as any).data.delta = lines[i]));
(multi.eventsByCut[at(base, "text block 1 ended") - 1]![0] as any).data.text = lines.join("") + "a0000004z";
const ended = at(base, "text block 1 ended");
await write("multi-E", multi, 0, { [mid]: "mid-text", [ended]: "text-ended" });
await write("multi-C-midtext", multi, at(base, "text 1 delta 2"), { [mid]: "mid-text", [ended]: "text-ended" });
await write("base-C-toolrunning-active", base, running, { [running]: "tool-running" }, true);
await write("multi-C-midtext-active", multi, at(base, "text 1 delta 2"), { [mid]: "mid-text", [ended]: "text-ended" }, true);
await write("rich-P", rich, rich.eventsByCut.length, {});
await write("rich-E", rich, 0, {});
await write("ours-P", ours, ours.eventsByCut.length, {});
await write("ours-E", ours, 0, {});
console.log("mid-text capture after step", mid, "tool-running capture after step", running);
