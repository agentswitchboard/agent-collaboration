// Separate-process pane watcher: never blocks the TUI under test. Logs every changed pane with its time and
// which probe markers are visible, and saves the frame text.
// Usage: bun pane-watch.ts <tmux> <socket cwd> <socket> <target> <run folder>
import { appendFileSync, existsSync, mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
const [tmux, cwd, socket, target, out] = process.argv.slice(2) as [string, string, string, string, string];
const epochNow = (): number => performance.timeOrigin + performance.now();
mkdirSync(join(out, "frames"), { recursive: true });
const markers = /MARK[A-Z]|[a-z]\d{7}z|DELTA-[A-Z]+|\b(?:streaming|running|completed)\b/g;
let last = ""; let n = 0;
while (!existsSync(join(out, "STOP"))) {
  const r = Bun.spawnSync([tmux, "-S", socket, "capture-pane", "-p", "-t", target], { cwd });
  const at = epochNow();
  if (r.exitCode === 0) {
    const pane = r.stdout.toString();
    if (pane !== last) {
      last = pane; n++;
      const seen = [...new Set(pane.match(markers) ?? [])];
      appendFileSync(join(out, "panes.jsonl"), JSON.stringify({ at, n, seen }) + "\n");
      if (n <= 400) writeFileSync(join(out, "frames", `${String(n).padStart(4, "0")}.txt`), pane);
    }
  }
  await Bun.sleep(4);
}
