// P / E / C(k) comparison over a fixture, on the real client data layer.
//   bun --conditions=browser compare.ts <fixture.json> <out.json> [label]
// S[k][j] = client state after opening from cut k (page + inbox) and receiving the events of steps k..j-1.
// P = S[n][n], E = S[0][n], C(k) = S[k][n]. Reachability: S[k][j] against S[j][j] for every k < j.
import { deliver, diff, type Difference, type Fixture, type Snapshot } from "./client-state.ts";

const [fixturePath, outPath, label = "fixture"] = process.argv.slice(2);
const fixture = JSON.parse(await Bun.file(fixturePath!).text()) as Fixture & { steps: { type: string; label: string }[] };
const n = fixture.eventsByCut.length;
const stepName = (i: number) => `${i + 1}:${fixture.steps[i]!.label}`;
const cutName = (k: number) => (k === 0 ? "E" : k === n ? "P" : `C(${k})`);
const kind = (d: Difference) =>
  (d.left === "«absent»" && d.right === "«undefined»") || (d.left === "«undefined»" && d.right === "«absent»")
    ? "key-present-as-undefined"
    : "value";
const show = (d: Difference) => `${d.path}: ${JSON.stringify(d.left)} | ${JSON.stringify(d.right)}`;

// ---- negative control ---------------------------------------------------------------------
const P1 = await deliver(fixture, n, n);
const P2 = await deliver(fixture, n, n);
const E1 = await deliver(fixture, 0, n);
const E2 = await deliver(fixture, 0, n);
const control = {
  "P vs P": diff(P1.snapshots.at(-1) as never, P2.snapshots.at(-1) as never).length,
  "E vs E": diff(E1.snapshots.at(-1) as never, E2.snapshots.at(-1) as never).length,
  "E vs E, every intermediate state": E1.snapshots.reduce((sum, s, i) => sum + diff(s as never, E2.snapshots[i] as never).length, 0),
};

// ---- the matrix -----------------------------------------------------------------------------
const S: Snapshot[][] = [];
const refetches: Record<string, string[]> = {};
for (let k = 0; k <= n; k++) {
  const run = await deliver(fixture, k, n);
  S[k] = [];
  run.snapshots.forEach((snapshot, offset) => (S[k]![k + offset] = snapshot));
  const extra = run.fetches.filter((f) => f.after > k).map((f) => `after step ${f.after} (${fixture.steps[f.after - 1]!.label}): ${f.path}`);
  if (extra.length) refetches[cutName(k)] = extra;
}
const final = [] as { delivery: string; cutAfter: string; differences: { kind: string; path: string; page: unknown; delivery: unknown }[] }[];
for (let k = 0; k <= n; k++) {
  const d = diff(S[n]![n] as never, S[k]![n] as never);
  final.push({
    delivery: cutName(k),
    cutAfter: k === 0 ? "(nothing in page)" : stepName(k - 1),
    differences: d.map((x) => ({ kind: kind(x), path: x.path, page: x.left, delivery: x.right })),
  });
}
// Same route with all events in one burst (no time for a client refetch between events).
const burst = [] as { delivery: string; differences: number; sameAsSettled: boolean }[];
for (let k = 0; k <= n; k++) {
  const run = await deliver(fixture, k, n, { settleBetweenSteps: false });
  const d = diff(S[n]![n] as never, run.snapshots.at(-1) as never);
  burst.push({ delivery: cutName(k), differences: d.length, sameAsSettled: diff(S[k]![n] as never, run.snapshots.at(-1) as never).length === 0 });
}

// ---- reachability: page at j versus (page at k + events k..j) ---------------------------------
type Agg = { kind: string; path: string; page: unknown; events: unknown; pairs: [number, number][] };
const reach = new Map<string, Agg>();
let pairsCompared = 0;
let pairsDiffering = 0;
let pairsDifferingByValue = 0;
for (let j = 1; j <= n; j++)
  for (let k = 0; k < j; k++) {
    pairsCompared++;
    const d = diff(S[j]![j] as never, S[k]![j] as never);
    if (d.length) pairsDiffering++;
    if (d.some((x) => kind(x) === "value")) pairsDifferingByValue++;
    for (const x of d) {
      const key = JSON.stringify([x.path, x.left, x.right]);
      const entry = reach.get(key) ?? { kind: kind(x), path: x.path, page: x.left, events: x.right, pairs: [] };
      entry.pairs.push([k, j]);
      reach.set(key, entry);
    }
  }
const ranges = (values: number[]) => {
  const sorted = [...new Set(values)].sort((a, b) => a - b);
  const out: string[] = [];
  for (let i = 0; i < sorted.length; i++) {
    let end = i;
    while (end + 1 < sorted.length && sorted[end + 1] === sorted[end]! + 1) end++;
    out.push(end === i ? `${sorted[i]}` : `${sorted[i]}-${sorted[end]}`);
    i = end;
  }
  return out.join(",");
};
const reachability = [...reach.values()].map((entry) => ({
  kind: entry.kind,
  path: entry.path,
  pageValue: entry.page,
  eventsValue: entry.events,
  pageCutK: ranges(entry.pairs.map((p) => p[0])),
  comparedAtJ: ranges(entry.pairs.map((p) => p[1])),
  firstSeenAtStep: stepName(Math.min(...entry.pairs.map((p) => p[1])) - 1),
  lastSeenAtStep: stepName(Math.max(...entry.pairs.map((p) => p[1])) - 1),
  stillAtEnd: entry.pairs.some((p) => p[1] === n),
}));

// ---- order: leave one step out, or swap two neighbours, on the all-events route ---------------
const variant = async (order: number[]) => {
  const altered: Fixture = {
    sessionID: fixture.sessionID,
    eventsByCut: order.map((i) => fixture.eventsByCut[i]!),
    // No page is ever re-read from an altered order unless the client asks; serve the canonical final page then.
    cuts: [fixture.cuts[0]!, ...order.map(() => fixture.cuts[n]!)],
  };
  const run = await deliver(altered, 0, order.length);
  const d = diff(S[n]![n] as never, run.snapshots.at(-1) as never).filter((x) => kind(x) === "value");
  return { d, refetched: run.fetches.filter((f) => f.after > 0).map((f) => f.path) };
};
const all = Array.from({ length: n }, (_, i) => i);
const omit = [] as { omitted: string; valueDifferences: string[]; clientRefetched: string[] }[];
for (let i = 0; i < n; i++) {
  const { d, refetched } = await variant(all.filter((x) => x !== i));
  omit.push({ omitted: stepName(i), valueDifferences: d.map(show), clientRefetched: refetched });
}
const swap = [] as { swapped: string; valueDifferences: string[]; clientRefetched: string[] }[];
for (let i = 0; i + 1 < n; i++) {
  const order = [...all];
  [order[i], order[i + 1]] = [order[i + 1]!, order[i]!];
  const { d, refetched } = await variant(order);
  swap.push({ swapped: `${stepName(i)} <-> ${stepName(i + 1)}`, valueDifferences: d.map(show), clientRefetched: refetched });
}

await Bun.write(
  outPath!,
  JSON.stringify({ label, steps: fixture.steps.map((s, i) => `${i + 1} ${s.type} (${s.label})`), control, final, burst, refetches, pairsCompared, pairsDiffering, pairsDifferingByValue, reachability, omit, swap, finalStateP: S[n]![n], finalStateE: S[0]![n] }, null, 1),
);

// ---- console summary ----------------------------------------------------------------------------
console.log(`# ${label}: ${n} steps`);
console.log("negative control:", JSON.stringify(control));
console.log("\n## final state versus P: differences per delivery (value / key-present-as-undefined)");
console.log(final.map((row) => `${row.delivery}=${row.differences.filter((d) => d.kind === "value").length}/${row.differences.filter((d) => d.kind !== "value").length}`).join(" "));
const grouped = new Map<string, { kind: string; ks: number[] }>();
final.forEach((row, k) => {
  for (const d of row.differences) {
    const key = `${d.path}: page=${JSON.stringify(d.page)} delivery=${JSON.stringify(d.delivery)}`;
    const entry = grouped.get(key) ?? { kind: d.kind, ks: [] };
    entry.ks.push(k);
    grouped.set(key, entry);
  }
});
for (const wanted of ["value", "key-present-as-undefined"]) {
  console.log(`\n### ${wanted} differences at the end, and the deliveries that show them (k = steps already in the page; 0 = E)`);
  for (const [key, entry] of grouped) if (entry.kind === wanted) console.log(`  k=${ranges(entry.ks)}  ${key}`);
}
console.log("\n## burst delivery", JSON.stringify(burst.filter((b) => !b.sameAsSettled)), "rows differing from settled:", burst.filter((b) => !b.sameAsSettled).length);
console.log("\n## client refetches after open", JSON.stringify(refetches, null, 1));
console.log(`\n## reachability: ${pairsCompared} (k,j) pairs, ${pairsDiffering} differ, ${pairsDifferingByValue} differ by value`);
for (const r of reachability.filter((r) => r.kind === "value"))
  console.log(`  ${r.path}\n      page=${JSON.stringify(r.pageValue)} events=${JSON.stringify(r.eventsValue)}\n      page cut k=${r.pageCutK}; seen at j=${r.comparedAtJ} (${r.firstSeenAtStep} .. ${r.lastSeenAtStep}); at end: ${r.stillAtEnd}`);
console.log("\n## omit one step (value differences in the final state)");
for (const o of omit) if (o.valueDifferences.length || o.clientRefetched.length) console.log(`  - ${o.omitted}: ${o.valueDifferences.length} diffs${o.clientRefetched.length ? " refetch " + o.clientRefetched.join(";") : ""}\n      ${o.valueDifferences.slice(0, 6).join("\n      ")}`);
console.log("  no effect:", omit.filter((o) => !o.valueDifferences.length).map((o) => o.omitted).join(" | "));
console.log("\n## swap neighbours (value differences in the final state)");
for (const o of swap) if (o.valueDifferences.length || o.clientRefetched.length) console.log(`  - ${o.swapped}: ${o.valueDifferences.length} diffs${o.clientRefetched.length ? " refetch " + o.clientRefetched.join(";") : ""}\n      ${o.valueDifferences.slice(0, 6).join("\n      ")}`);
console.log("  no effect:", swap.filter((o) => !o.valueDifferences.length).length, "of", swap.length);
