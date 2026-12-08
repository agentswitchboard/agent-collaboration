// Pane poller for the client-load experiment. A separate process, so polling never blocks the
// screen under test. It captures the tmux pane in a loop and records, for every poll, which
// numbered tokens (`<letter><7 digits>z`) are on screen and whether they are in unbroken order.
// Usage: bun poll.ts <tmux> <socket cwd> <socket> <target> <run folder> <pause ms>
import { appendFileSync, existsSync, mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const [tmux, socketCwd, socket, target, out, pauseText] = process.argv.slice(2) as [string, string, string, string, string, string];
const pause = Number(pauseText);
const epochNow = (): number => performance.timeOrigin + performance.now();
mkdirSync(join(out, "frames"), { recursive: true });
const pollFile = join(out, "polls.jsonl");
const tokenPattern = /([a-z])(\d{7})z/g;
// Stream letters hold consecutive numbers; history markers (`h`) are one per message and sparse.
const consecutiveLetters = new Set(["s", "t"]);

let pending: string[] = [];
let polls = 0;
let lastFrameSaved = 0;
let anomaliesSaved = 0;
let lastPane = "";
const firstSeen: Record<string, Record<number, number>> = {};

while (!existsSync(join(out, "STOP"))) {
  const started = epochNow();
  const result = Bun.spawnSync([tmux, "-S", socket, "capture-pane", "-p", "-t", target], { cwd: socketCwd });
  const ended = epochNow();
  if (result.exitCode !== 0) {
    await Bun.sleep(5);
    continue;
  }
  polls++;
  const pane = result.stdout.toString();
  const changed = pane !== lastPane;
  lastPane = pane;
  if (changed) {
    const letters: Record<string, { min: number; max: number; count: number; ordered: boolean; fresh: number[]; breaks: string[] }> = {};
    const previous: Record<string, number> = {};
    for (const match of pane.matchAll(tokenPattern)) {
      const letter = match[1]!;
      const number = Number(match[2]);
      const entry = (letters[letter] ??= { min: number, max: number, count: 0, ordered: true, fresh: [], breaks: [] });
      entry.count++;
      entry.min = Math.min(entry.min, number);
      entry.max = Math.max(entry.max, number);
      if (previous[letter] !== undefined && number !== previous[letter]! + 1 && consecutiveLetters.has(letter)) {
        entry.ordered = false;
        // Where the order breaks, so the analysis can tell one lasting break from many passing ones.
        if (entry.breaks.length < 8) entry.breaks.push(`${previous[letter]}>${number}`);
      }
      previous[letter] = number;
      const seen = (firstSeen[letter] ??= {});
      if (seen[number] === undefined) {
        seen[number] = ended;
        entry.fresh.push(number);
      }
    }
    const broken = Object.entries(letters).some(([letter, entry]) => consecutiveLetters.has(letter) && !entry.ordered);
    let frame: string | undefined;
    if (broken && anomaliesSaved < 120) {
      frame = `anomaly-${String(polls).padStart(6, "0")}.txt`;
      anomaliesSaved++;
    } else if (ended - lastFrameSaved >= 250) {
      frame = `frame-${String(polls).padStart(6, "0")}.txt`;
      lastFrameSaved = ended;
    }
    if (frame) writeFileSync(join(out, "frames", frame), pane);
    // Fresh tokens are stored as [first, last] of the run seen for the first time in this poll.
    const compact = Object.fromEntries(
      Object.entries(letters).map(([letter, entry]) => [
        letter,
        {
          min: entry.min,
          max: entry.max,
          count: entry.count,
          ordered: entry.ordered,
          breaks: entry.breaks.length === 0 ? undefined : entry.breaks,
          fresh: entry.fresh.length === 0 ? undefined : [Math.min(...entry.fresh), Math.max(...entry.fresh), entry.fresh.length],
        },
      ]),
    );
    // Link-hidden additions: is the reconnect overlay (or any connection text) on the pane, and the first
    // non-empty row (the scroll position).
    const overlay = /Connection lost|Reconnecting|Restarting service/.test(pane);
    const connectionText = /onnect/.test(pane);
    const linkLine = /link lost \d+ s/.test(pane);
    const toastLine = /toastmark/.test(pane);
    const lines = pane.split("\n");
    const title = lines[0]?.trim().slice(0, 40);
    const top = lines[1]?.trim().slice(0, 100);
    pending.push(JSON.stringify({ poll: polls, started, ended, changed: true, letters: compact, frame, overlay, connectionText, title, top, linkLine, toastLine }));
  } else {
    pending.push(JSON.stringify({ poll: polls, started, ended, changed: false }));
  }
  if (pending.length >= 50) {
    appendFileSync(pollFile, `${pending.join("\n")}\n`);
    pending = [];
  }
  if (pause > 0) await Bun.sleep(pause);
}
if (pending.length > 0) appendFileSync(pollFile, `${pending.join("\n")}\n`);
writeFileSync(join(out, "first-seen.json"), JSON.stringify(firstSeen));
