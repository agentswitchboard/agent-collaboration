import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { z } from "zod";

const root = fileURLToPath(new URL("./tables/", import.meta.url));
const controllers = ["quinn-cubic", "quinn-bbr", "quiche-cubic", "quiche-bbr2"] as const;
const treatments = [
  "stock",
  "phone-probe",
  "fresh-stream",
  "hold-bulk",
  "defer-history",
  "quick-ack",
] as const;
const profiles = ["phone", "worse"] as const;
const outages = [2000, 5000, 10_000, 30_000] as const;
type Treatment = (typeof treatments)[number];

const microseconds = z.number().int().nonnegative();
const time = microseconds.nullable();
const state = z.object({
  srtt_us: microseconds,
  latest_rtt_us: microseconds,
  var_us: microseconds,
  cwnd: microseconds,
  in_flight: microseconds,
  pto_count: microseconds,
  loss_at_us: time,
  pace_at_us: time,
});
const receipt = z.object({
  controller: z.enum(controllers),
  profile: z.enum(profiles),
  blackout_ms: z.number().int(),
  history: z.boolean(),
  reverse: z.boolean(),
  phase: z.number().int().min(0).max(19),
  seed: z.number().int().min(4104).max(4123),
  fix: z.enum(treatments),
  cut_us: microseconds,
  returned_us: microseconds,
  first_us: time,
  stable_us: time,
  confirmed_us: time,
  history_finish_us: time,
  trace: z.object({
    at_cut: state,
    at_return: state,
    at_return_250ms: state.nullable(),
    at_return_2s: state.nullable(),
    first_router_packet_us: time,
    first_reverse_packet_us: time,
    first_application_reverse_us: time,
    first_fresh_state: state.nullable(),
    pre_cut_ack_us: time,
    pre_cut_ack_rtt_us: microseconds,
    peak_srtt_before_fresh_us: microseconds,
    peak_pto_before_fresh: microseconds,
  }),
});
type Row = z.infer<typeof receipt>;
type Metric = "first_us" | "stable_us";

interface Loaded {
  rows: Row[];
  cells: number;
  rejected: { file: string; error: unknown }[];
}

function cellKey(row: Row): string {
  return [
    row.controller,
    row.profile,
    row.blackout_ms,
    row.history ? "capped" : "none",
    row.reverse ? "on" : "off",
  ].join("_");
}

function keyWithoutController(row: Row): string {
  return [row.profile, row.blackout_ms, row.history, row.reverse, row.phase, row.seed].join("/");
}

function readTreatment(treatment: Treatment): Loaded {
  const base = join(root, treatment);
  const cellsPath = join(base, "cells.tsv");
  const result: Loaded = { rows: [], cells: 0, rejected: [] };
  if (!existsSync(cellsPath)) return result;
  const [, ...done] = readFileSync(cellsPath, "utf8").trim().split("\n");
  const unique = new Set<string>();
  for (const meta of done) {
    const key = meta.split("\t").slice(0, 5).join("_");
    if (!key) continue;
    const path = join(base, key + ".jsonl");
    const lines = readFileSync(path, "utf8").trim().split("\n");
    result.cells += 1;
    for (const text of lines) {
      if (!text) continue;
      const input: unknown = JSON.parse(text);
      const converted = receipt.safeParse(input);
      if (!converted.success) {
        result.rejected.push({ file: key, error: input });
        continue;
      }
      const row = converted.data;
      if (
        cellKey(row) !== key ||
        row.fix !== treatment ||
        !outages.some((item) => item === row.blackout_ms)
      )
        throw Error("row does not match its declared treatment and cell " + key);
      const trial = row.controller + "/" + keyWithoutController(row);
      if (unique.has(trial)) throw Error("duplicate " + trial);
      unique.add(trial);
      if (row.first_us !== null && row.first_us > 30_000_000)
        throw Error("first past cutoff " + trial);
      if (
        row.stable_us !== null &&
        (row.first_us === null ||
          row.stable_us < row.first_us ||
          row.confirmed_us === null ||
          row.confirmed_us > row.returned_us + 30_000_000)
      )
        throw Error("invalid sustained recovery " + trial);
      result.rows.push(row);
    }
  }
  return result;
}

interface Distribution {
  trials: number;
  p50_ms: number | null;
  p90_ms: number | null;
  worst_observed_ms: number | null;
  never: number;
}

function millisecondRank(values: readonly number[], quantile: number): number | null {
  const chosen = values[Math.ceil(quantile * values.length) - 1];
  return Number.isFinite(chosen) ? Math.round(chosen / 1000) : null;
}

function distribution(rows: readonly Row[], metric: Metric): Distribution {
  const values = rows.map((row) => row[metric] ?? Infinity).sort((a, b) => a - b);
  const never = values.filter((value) => value === Infinity).length;
  return {
    trials: rows.length,
    p50_ms: millisecondRank(values, 0.5),
    p90_ms: millisecondRank(values, 0.9),
    worst_observed_ms: millisecondRank(values.slice(0, values.length - never), 1),
    never,
  };
}

function pairMetrics(baseline: readonly Row[], changed: readonly Row[], metric: Metric) {
  const previous = new Map(baseline.map((row) => [keyWithoutController(row), row[metric]]));
  const differences: number[] = [];
  let n = 0,
    faster = 0,
    slower = 0,
    tied = 0,
    bothCensored = 0,
    recovered = 0,
    regressed = 0;
  for (const row of changed) {
    const before = previous.get(keyWithoutController(row));
    if (before === undefined) continue;
    const after = row[metric];
    n += 1;
    if (before === null && after === null) {
      bothCensored += 1;
      continue;
    }
    if (before === null) {
      recovered += 1;
      faster += 1;
      continue;
    }
    if (after === null) {
      regressed += 1;
      slower += 1;
      continue;
    }
    differences.push(after - before);
    if (after < before) faster += 1;
    else if (after > before) slower += 1;
    else tied += 1;
  }
  differences.sort((a, b) => a - b);
  return {
    n,
    faster,
    slower,
    tied,
    bothCensored,
    recovered,
    regressed,
    median_finite_delta_ms: millisecondRank(differences, 0.5),
  };
}

function fmt(value: number | null): string {
  return value === null ? "—" : String(value);
}

function fmtDistribution(d: Distribution): string {
  return [d.p50_ms, d.p90_ms, d.worst_observed_ms, d.never].map(fmt).join(" / ");
}

function slowStates(rows: readonly Row[]): Row[] {
  const groups = new Map<string, Row[]>();
  for (const row of rows) {
    const key = cellKey(row);
    const available = groups.get(key);
    if (available) available.push(row);
    else groups.set(key, [row]);
  }
  return [...groups.values()].flatMap((group) => {
    const ranked = group.map((row) => row.first_us ?? Infinity).sort((a, b) => a - b);
    const boundary = ranked[Math.floor(ranked.length * 0.9)];
    return group.filter((row) => (row.first_us ?? Infinity) >= boundary);
  });
}

function diagnosis(row: Row): "old-ack" | "probe-full" | "probe-spare" | "after-wire" | "other" {
  const s = row.trace.at_return;
  const nominalRttUs = row.profile === "phone" ? 300_000 : 460_000;
  const firstWire = row.trace.first_router_packet_us ?? Infinity;
  const windowFull = s.cwnd - s.in_flight < 1200;
  const lossDelay = s.loss_at_us === null ? null : s.loss_at_us - row.returned_us;
  if (row.trace.pre_cut_ack_us !== null && row.trace.peak_srtt_before_fresh_us > s.srtt_us * 1.5)
    return "old-ack";
  if (
    s.pto_count > 0 &&
    lossDelay !== null &&
    lossDelay > nominalRttUs &&
    (firstWire === Infinity || Math.abs(firstWire - lossDelay) <= 5_000)
  ) {
    return windowFull ? "probe-full" : "probe-spare";
  }
  if ((row.first_us ?? Infinity) - firstWire > 2 * nominalRttUs) return "after-wire";
  return "other";
}

const stock = readTreatment("stock");
const fixes = treatments.slice(1).map((mode) => [mode, readTreatment(mode)] as const);
const aggregate = controllers.flatMap((controller) =>
  outages.map((outage) => {
    const rows = stock.rows.filter(
      (row) => row.controller === controller && row.blackout_ms === outage,
    );
    return {
      controller,
      outage,
      first: distribution(rows, "first_us"),
      stable: distribution(rows, "stable_us"),
    };
  }),
);
const baselineTable =
  [
    "| Controller | Outage | Trials | First fresh ms | Sustained ms |",
    "| --- | ---: | ---: | ---: | ---: |",
    ...aggregate.map(({ controller, outage, first, stable }) =>
      [
        "",
        controller,
        String(outage / 1000) + " s",
        first.trials,
        fmtDistribution(first),
        fmtDistribution(stable),
        "",
      ].join(" | "),
    ),
  ].join("\n") + "\n";
writeFileSync(join(root, "recovery-table.md"), baselineTable);

const conditions = profiles.flatMap((profile) =>
  outages.flatMap((outage) =>
    [false, true].flatMap((history) =>
      [false, true].flatMap((reverse) =>
        controllers.map((controller) => {
          const rows = stock.rows.filter(
            (row) =>
              row.controller === controller &&
              row.profile === profile &&
              row.blackout_ms === outage &&
              row.history === history &&
              row.reverse === reverse,
          );
          return {
            profile,
            outage,
            history,
            reverse,
            controller,
            first: distribution(rows, "first_us"),
            stable: distribution(rows, "stable_us"),
          };
        }),
      ),
    ),
  ),
);
writeFileSync(
  join(root, "conditions.tsv"),
  [
    "profile\toutage_ms\thistory\treverse\tcontroller\tn\tfirst_p50_ms\tfirst_p90_ms\tfirst_worst_observed_ms\tfirst_never\tstable_p50_ms\tstable_p90_ms\tstable_worst_observed_ms\tstable_never",
    ...conditions.map((entry) =>
      [
        entry.profile,
        entry.outage,
        entry.history,
        entry.reverse,
        entry.controller,
        entry.first.trials,
        entry.first.p50_ms,
        entry.first.p90_ms,
        entry.first.worst_observed_ms,
        entry.first.never,
        entry.stable.p50_ms,
        entry.stable.p90_ms,
        entry.stable.worst_observed_ms,
        entry.stable.never,
      ].join("\t"),
    ),
  ].join("\n") + "\n",
);

const slow = slowStates(stock.rows);
const slowEntries = controllers.map((controller) => {
  const rows = slow.filter((row) => row.controller === controller);
  const kinds = ["old-ack", "probe-full", "probe-spare", "after-wire", "other"] as const;
  const categories = Object.fromEntries(
    kinds.map((kind) => [kind, rows.filter((row) => diagnosis(row) === kind).length]),
  );
  const phases = Array.from({ length: 20 }, (_, phase) => ({
    phase,
    slow: rows.filter((row) => row.phase === phase).length,
    total: stock.rows.filter((row) => row.controller === controller && row.phase === phase).length,
  }));
  const examples = kinds.flatMap((kind) => {
    const sample = rows
      .filter((row) => diagnosis(row) === kind && row.first_us !== null)
      .sort((a, b) => (b.first_us ?? 0) - (a.first_us ?? 0))[0];
    return sample ? [{ kind, row: sample }] : [];
  });
  return { controller, slow: rows.length, categories, phases, examples };
});

const candidates = stock.rows.filter((row) => row.controller === "quiche-bbr2");
const rival = stock.rows.filter((row) => row.controller === "quiche-cubic");
const headToHead = ["all", ...profiles].map((name) => {
  const subset = (rows: readonly Row[]) =>
    name === "all" ? rows : rows.filter((row) => row.profile === name);
  return {
    filter: name,
    first: pairMetrics(subset(rival), subset(candidates), "first_us"),
    stable: pairMetrics(subset(rival), subset(candidates), "stable_us"),
  };
});

const fixResults = fixes.flatMap(([treatment, modified]) =>
  controllers.map((controller) => {
    const baseline = stock.rows.filter((row) => row.controller === controller);
    const after = modified.rows.filter((row) => row.controller === controller);
    const groups = [
      { name: "all", subset: baseline },
      { name: "reverse-off", subset: baseline.filter((row) => !row.reverse) },
      {
        name: "phone-five-second-capped-reverse-on",
        subset: baseline.filter(
          (row) =>
            row.profile === "phone" && row.blackout_ms === 5000 && row.history && row.reverse,
        ),
      },
      {
        name: "return-probe-timer-full",
        subset: baseline.filter((row) => diagnosis(row) === "probe-full"),
      },
      { name: "old-ack-RTT-jump", subset: baseline.filter((row) => diagnosis(row) === "old-ack") },
      {
        name: "slow-after-wire",
        subset: slow.filter(
          (row) => row.controller === controller && diagnosis(row) === "after-wire",
        ),
      },
    ];
    return {
      controller,
      treatment,
      groups: groups.map(({ name, subset }) => {
        const keys = new Set(subset.map(keyWithoutController));
        const matchedAfter = after.filter((row) => keys.has(keyWithoutController(row)));
        const available = new Set(matchedAfter.map(keyWithoutController));
        const matchedBefore = subset.filter((row) => available.has(keyWithoutController(row)));
        return {
          name,
          firstBefore: distribution(matchedBefore, "first_us"),
          firstAfter: distribution(matchedAfter, "first_us"),
          stableBefore: distribution(matchedBefore, "stable_us"),
          stableAfter: distribution(matchedAfter, "stable_us"),
          firstPairs: pairMetrics(matchedBefore, matchedAfter, "first_us"),
          stablePairs: pairMetrics(matchedBefore, matchedAfter, "stable_us"),
        };
      }),
    };
  }),
);

const report = {
  coverage: [
    { mode: "stock", cells: stock.cells, trials: stock.rows.length, rejected: stock.rejected },
    ...fixes.map(([mode, data]) => ({
      mode,
      cells: data.cells,
      trials: data.rows.length,
      rejected: data.rejected,
    })),
  ],
  aggregate,
  conditions,
  headToHead,
  slowEntries,
  fixResults,
};
writeFileSync(join(root, "aggregate.json"), JSON.stringify(report) + "\n");
console.log(
  JSON.stringify(
    report.coverage.map(({ mode, cells, trials, rejected }) => ({
      mode,
      cells,
      trials,
      rejected: rejected.length,
    })),
  ),
);
