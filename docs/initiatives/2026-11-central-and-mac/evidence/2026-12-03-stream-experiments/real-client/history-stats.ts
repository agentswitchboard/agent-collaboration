// Prints the realised size statistics of the generated history for each session length.
// Usage: bun history-stats.ts
import { createHistory } from "./history";

for (const count of [20, 200, 2000, 10000]) {
  const history = createHistory({ count, seed: 7, mode: "eager" }, Date.now());
  console.log(JSON.stringify({ count, buildMs: Math.round(history.buildMs * 10) / 10, ...history.stats() }));
}
