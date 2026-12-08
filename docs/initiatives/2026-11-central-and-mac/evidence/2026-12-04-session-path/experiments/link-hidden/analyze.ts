// Summarises link-hidden run folders. Usage: bun analyze.ts <run folder>... > summary.json
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { basename, join } from "node:path";

const tokenRe = /([stp])(\d{7})z/g;
function lines(file: string): any[] {
  return existsSync(file) ? readFileSync(file, "utf8").split("\n").filter(Boolean).map((l) => JSON.parse(l)) : [];
}
function pane(run: string, name: string): string {
  const f = join(run, `${name}.txt`);
  return existsSync(f) ? readFileSync(f, "utf8") : "";
}
const out: any[] = [];
for (const run of process.argv.slice(2)) {
  const trace = lines(join(run, "trace.jsonl"));
  const polls = lines(join(run, "polls.jsonl"));
  const scenario = JSON.parse(readFileSync(join(run, "..", "..", "scenarios", basename(run).replace(/-\d{6}$/, "") + ".json"), "utf8"));
  const turn = trace.find((t) => t.name === "turn-start");
  if (!turn) {
    out.push({ run, error: "no turn-start" });
    continue;
  }
  const D = turn.at + turn.D;
  const R = turn.at + turn.R;
  const dropMark = trace.find((t) => t.name === "link-drop");
  const returnMark = trace.find((t) => t.name === "link-return");
  const Dx = dropMark?.at ?? D;
  const Rx = returnMark?.at ?? R;
  const rel = (at: number) => Math.round(at - Dx);
  const calls = trace
    .filter((t) => (t.kind === "request" || t.kind === "response-released") && t.at >= Dx && t.at <= Rx + 10_000)
    .map((t) => `D+${rel(t.at)} ${t.kind === "response-released" ? "RELEASED " : ""}${t.method} ${t.path}${t.query?.cursor ? "?cursor" : t.query?.limit ? `?limit=${t.query.limit}` : ""}${t.disposition && t.disposition !== "served" ? ` [${t.disposition}]` : ""}`);
  const callsAfterReturn = trace.filter((t) => t.kind === "request" && t.at >= Rx && t.at <= Rx + 10_000);
  // Overlay
  const changed = polls.filter((p) => p.changed);
  const overlayPolls = changed.filter((p) => p.overlay);
  const firstOverlay = overlayPolls[0];
  const lastOverlay = overlayPolls.at(-1);
  const clearedPoll = lastOverlay ? changed.find((p) => p.poll > lastOverlay.poll && !p.overlay) : undefined;
  // Spinner during the outage: distinct title glyphs seen between D and R
  const outagePolls = changed.filter((p) => p.ended >= Dx && p.ended < Rx);
  const titleGlyphs = new Set(outagePolls.map((p) => (p.title ?? "").slice(0, 1)));
  // Scroll position: first transcript row before the drop vs 10 s after the return
  const rowBefore = pane(run, "01-before-drop").split("\n")[1]?.trim();
  const rowAfter = pane(run, "06-after-return-10000ms").split("\n")[1]?.trim();
  const rowAfterEnd = pane(run, "07-turn-ended-scroll-untouched").split("\n")[1]?.trim();
  // Pages
  const pagesBefore = trace.filter((t) => t.kind === "page" && t.at < Dx);
  const pagesAfter = trace.filter((t) => t.kind === "page" && t.at >= Dx);
  // Tokens on the final sweep (bottom pane + every sweep pane)
  const sweepNames = readdirSync(run).filter((f) => /^sweep-\d+\.txt$/.test(f) || f === "08-final-bottom.txt");
  const seen: Record<string, Set<number>> = { s: new Set(), t: new Set(), p: new Set() };
  const breaks: string[] = [];
  for (const name of sweepNames) {
    const text = readFileSync(join(run, name), "utf8");
    const previous: Record<string, number> = {};
    for (const m of text.matchAll(tokenRe)) {
      const letter = m[1]!;
      const n = Number(m[2]);
      seen[letter]!.add(n);
      if (letter !== "p" && previous[letter] !== undefined && n !== previous[letter]! + 1) breaks.push(`${name}: ${letter}${previous[letter]}>${n}`);
      previous[letter] = n;
    }
  }
  const missing = (letter: string, count: number) => {
    const miss: number[] = [];
    for (let n = 1; n <= count; n++) if (!seen[letter]!.has(n)) miss.push(n);
    return miss;
  };
  const missS = missing("s", turn.reply1Tokens);
  const missT = missing("t", turn.reply2Tokens);
  const extraS = [...seen.s!].filter((n) => n > turn.reply1Tokens);
  const extraT = [...seen.t!].filter((n) => n > turn.reply2Tokens);
  // Live order breaks in polls after the return (torn captures last one poll; report those lasting 2+)
  const afterPolls = changed.filter((p) => p.ended >= Rx);
  let worstRun = 0;
  let current = 0;
  let lastKey = "";
  for (const p of afterPolls) {
    const b = Object.entries(p.letters ?? {}).filter(([l, e]: any) => (l === "s" || l === "t") && !e.ordered).map(([l, e]: any) => `${l}:${(e.breaks ?? []).join(",")}`).join("|");
    if (b && b === lastKey) current++;
    else current = b ? 1 : 0;
    lastKey = b;
    worstRun = Math.max(worstRun, current);
  }
  // Prompt sub-case
  const typed = trace.filter((t) => t.name?.startsWith("prompt-"));
  const promptCalls = trace.filter((t) => (t.kind === "request" || t.kind === "response-released") && /\/(model|prompt)$/.test(t.path ?? "")).map((t) => `D+${rel(t.at)} ${t.kind === "response-released" ? "RELEASED" : t.disposition} ${t.method} ${t.path.split("/").pop()}`);
  const forwarded = trace.filter((t) => t.kind === "prompt-forwarded").map((t) => `D+${rel(t.at)} ${t.text}`);
  const firstSeenFile = join(run, "first-seen.json");
  const firstSeen = existsSync(firstSeenFile) ? JSON.parse(readFileSync(firstSeenFile, "utf8")) : {};
  const promptFirstSeen = Object.fromEntries(Object.entries(firstSeen.p ?? {}).map(([n, at]) => [n, `D+${rel(at as number)}`]));
  const finalPane = pane(run, "08-final-bottom");
  const order = [...finalPane.matchAll(/prompt (one|two) p\d+z|t(\d{7})z|LIVETOOL/g)].map((m) => m[0]).filter((x, i, a) => !/^t/.test(x) || !/^t/.test(a[i - 1] ?? "")).map((x) => (/^t/.test(x) ? "reply2…" : x));
  out.push({
    run: basename(run),
    mode: scenario.mode,
    outageMs: scenario.outageMs,
    prompt: scenario.prompt,
    load: readFileSync(join(run, "loadavg.txt"), "utf8").trim().replace(/\n/g, " | "),
    dropActualMs: dropMark ? Math.round(dropMark.at - turn.at) : null,
    returnActualMs: returnMark ? Math.round(returnMark.at - turn.at) : null,
    hiddenFlush: trace.find((t) => t.name === "hidden-flush"),
    returnMark,
    calls,
    callsAfterReturnCount: callsAfterReturn.length,
    overlay: {
      polls: overlayPolls.length,
      firstSeenAfterDropMs: firstOverlay ? rel(firstOverlay.ended) : null,
      lastSeenAfterReturnMs: lastOverlay ? Math.round(lastOverlay.ended - Rx) : null,
      clearedAfterReturnMs: clearedPoll ? Math.round(clearedPoll.ended - Rx) : null,
      // Any connection wording in a saved frame (the sidebar's "Connect provider" hint excluded).
      framesWithConnectionWords: readdirSync(join(run, "frames")).filter((f) => /Connection|[Rr]econnect|[Dd]isconnect|[Oo]ffline|[Ss]tale/.test(readFileSync(join(run, "frames", f), "utf8"))).length,
      framesSaved: readdirSync(join(run, "frames")).length,
    },
    outageTitleGlyphs: [...titleGlyphs].join(""),
    outageChangedPolls: outagePolls.length,
    scroll: { rowBefore, rowAfter10s: rowAfter, same: rowBefore === rowAfter, rowAfterTurnEnd: rowAfterEnd, sameAtTurnEnd: rowBefore === rowAfterEnd },
    pages: {
      beforeDrop: pagesBefore.map((p) => `${p.cursor ? "older" : "newest"}:${p.count}`),
      messagesServedBeforeDrop: pagesBefore.reduce((a, p) => a + p.count, 0),
      afterDrop: pagesAfter.map((p) => `D+${rel(p.at)} ${p.cursor ? "older" : "newest"}:${p.count} newestIndex=${p.newest}`),
    },
    tokens: {
      reply1: turn.reply1Tokens,
      reply2: turn.reply2Tokens,
      missingS: missS.length > 20 ? `${missS.length} missing (${missS[0]}..${missS.at(-1)})` : missS,
      missingT: missT.length > 20 ? `${missT.length} missing (${missT[0]}..${missT.at(-1)})` : missT,
      extra: [...extraS.map((n) => `s${n}`), ...extraT.map((n) => `t${n}`)],
      sweepPanes: sweepNames.length,
      orderBreaksInSweep: breaks.slice(0, 12),
      orderBreakCount: breaks.length,
      liveBreakLongestSamePollsAfterReturn: worstRun,
    },
    prompt: scenario.prompt === "none" ? undefined : { typed: typed.map((t) => `${t.name} D+${rel(t.at)}`), promptCalls, forwarded, promptFirstSeen, finalOrder: order },
    scriptError: trace.find((t) => t.kind === "script-error")?.message?.slice(0, 300),
  });
}
console.log(JSON.stringify(out, null, 1));
