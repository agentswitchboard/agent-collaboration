// Turns client-load run folders into numbers. For each run folder given it writes summary.json
// next to the trace; with several folders of one scenario it prints median and worst per metric.
// Usage: bun analyze.ts <run folder>...
import { existsSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { basename, join } from "node:path";

type Row = Record<string, any>;
const readLines = (file: string): Row[] =>
  existsSync(file)
    ? readFileSync(file, "utf8")
        .split("\n")
        .filter(Boolean)
        .map((line) => JSON.parse(line))
    : [];
const quantile = (values: number[], q: number): number | undefined => {
  if (values.length === 0) return undefined;
  const sorted = [...values].sort((a, b) => a - b);
  return sorted[Math.min(sorted.length - 1, Math.floor(q * sorted.length))];
};
const median = (values: number[]): number | undefined => {
  if (values.length === 0) return undefined;
  const sorted = [...values].sort((a, b) => a - b);
  const middle = sorted.length >> 1;
  return sorted.length % 2 ? sorted[middle] : (sorted[middle - 1]! + sorted[middle]!) / 2;
};
const round = (value: number | undefined, digits = 1): number | undefined =>
  value === undefined ? undefined : Math.round(value * 10 ** digits) / 10 ** digits;
const tokensIn = (text: string, letter: string): number[] =>
  [...text.matchAll(new RegExp(`${letter}(\\d{7})z`, "g"))].map((match) => Number(match[1]));

interface Sweep {
  captures: number;
  distinct: number;
  lowest?: number;
  highest?: number;
  missing: number[];
  breaks: string[];
}
/** Reads a page-up sweep: which tokens were seen, and every place a capture's order is broken. */
function readSweep(folder: string, prefix: string, letter: string, expected: number): Sweep | undefined {
  const files = readdirSync(folder)
    .filter((name) => name.startsWith(`${prefix}-`) && /-\d{3}\.txt$/.test(name) && name.slice(0, -8) === prefix)
    .sort();
  if (files.length === 0) return undefined;
  const seen = new Set<number>();
  const breaks = new Set<string>();
  for (const file of files) {
    const numbers = tokensIn(readFileSync(join(folder, file), "utf8"), letter);
    numbers.forEach((number, index) => {
      seen.add(number);
      if (index > 0 && number !== numbers[index - 1]! + 1) breaks.add(`${numbers[index - 1]}->${number}`);
    });
  }
  const missing: number[] = [];
  for (let number = 1; number <= expected; number++) if (!seen.has(number)) missing.push(number);
  const all = [...seen];
  return {
    captures: files.length,
    distinct: seen.size,
    lowest: all.length ? Math.min(...all) : undefined,
    highest: all.length ? Math.max(...all) : undefined,
    missing,
    breaks: [...breaks],
  };
}
const ranges = (numbers: number[]): string => {
  const parts: string[] = [];
  let start: number | undefined;
  let previous: number | undefined;
  for (const number of numbers) {
    if (start === undefined) start = number;
    else if (number !== previous! + 1) {
      parts.push(start === previous ? `${start}` : `${start}-${previous}`);
      start = number;
    }
    previous = number;
  }
  if (start !== undefined) parts.push(start === previous ? `${start}` : `${start}-${previous}`);
  return parts.join(",");
};

function analyze(folder: string): Row {
  const trace = readLines(join(folder, "trace.jsonl"));
  const polls = readLines(join(folder, "polls.jsonl"));
  const firstSeen: Record<string, Record<string, number>> = existsSync(join(folder, "first-seen.json"))
    ? JSON.parse(readFileSync(join(folder, "first-seen.json"), "utf8"))
    : {};
  const stream: Row | undefined = existsSync(join(folder, "stream.json"))
    ? JSON.parse(readFileSync(join(folder, "stream.json"), "utf8"))
    : undefined;
  const scenario = trace.find((row) => row.kind === "launch")?.scenario as string;
  const mark = (name: string): Row | undefined => trace.find((row) => row.kind === "mark" && row.name === name);
  const samples = trace.filter((row) => row.kind === "sample");
  const labelled = (label: string): Row | undefined => samples.find((row) => row.label === label);
  const spawn = Number(readFileSync(join(folder, "spawn-epoch.txt"), "utf8")) * 1000;
  const origin = mark("entry")!.timeOrigin as number;
  const load = readFileSync(join(folder, "loadavg.txt"), "utf8").match(/\{ ([\d.]+) /g)?.map((part) => Number(part.slice(2))) ?? [];
  const pollGaps = polls.slice(1).map((poll, index) => poll.ended - polls[index]!.ended);
  const megabytes = (bytes: number | undefined): number | undefined => (bytes === undefined ? undefined : round(bytes / 1048576, 1));
  const summary: Row = {
    scenario,
    folder: basename(folder),
    load1Start: load[0],
    load1End: load[1],
    finished: existsSync(join(folder, "DONE")),
    errors: trace.filter((row) => row.kind === "script-error" || row.kind === "tui-error").map((row) => row.message),
    pollPeriodP50Ms: round(median(pollGaps)),
    pollPeriodP95Ms: round(quantile(pollGaps, 0.95)),
    pollPeriodMaxMs: round(quantile(pollGaps, 1)),
    spawnToProcessMs: round(origin - spawn),
    processToEntryMs: round(mark("entry")!.at - origin),
    historyBuildMs: round(mark("history-ready")?.buildMs, 2),
    processToTuiRunMs: round(mark("tui-run")!.at - origin),
  };

  // ---- Opening ----
  const firstPage = trace.find((row) => row.kind === "page");
  if (firstPage) {
    const taken = trace.find((row) => row.kind === "page-body-taken" && row.sequence === firstPage.sequence);
    const drained = trace.find((row) => row.kind === "page-body-drained" && row.sequence === firstPage.sequence);
    Object.assign(summary, {
      spawnToFirstPageRequestMs: round(firstPage.at - spawn),
      processToFirstPageRequestMs: round(firstPage.at - origin),
      tuiRunToFirstPageRequestMs: round(firstPage.at - mark("tui-run")!.at),
      firstPageBuildMs: round(firstPage.buildMs, 3),
      firstPageBytes: firstPage.bytes,
      firstPageMessages: firstPage.count,
      firstPageBodyTakenMs: taken ? round(taken.at - firstPage.at, 2) : undefined,
      firstPageBodyDrainedMs: drained ? round(drained.at - firstPage.at, 2) : undefined,
    });
    // The newest generated message ends with the marker h<its index>z.
    const newestGenerated = (mark("history-ready")?.count ?? 0) - 1;
    const newestMarker = firstSeen.h?.[String(newestGenerated)];
    if (newestMarker !== undefined)
      Object.assign(summary, {
        spawnToMarkerVisibleMs: round(newestMarker - spawn),
        processToMarkerVisibleMs: round(newestMarker - origin),
        tuiRunToMarkerVisibleMs: round(newestMarker - mark("tui-run")!.at),
        firstPageRequestToMarkerVisibleMs: round(newestMarker - firstPage.at),
      });
    else summary.newestMarkerSeen = false;
  }
  // `ps` resident size nearest to a moment (it includes the mapped executable; see NOTES).
  const psSamples = existsSync(join(folder, "ps.log"))
    ? readFileSync(join(folder, "ps.log"), "utf8")
        .split("\n")
        .map((line) => line.trim().split(/\s+/).map(Number))
        .filter((pair) => pair.length === 2 && pair[1]! > 0)
    : [];
  const psNear = (at: number): number | undefined => {
    let best: number[] | undefined;
    for (const pair of psSamples) if (!best || Math.abs(pair[0]! * 1000 - at) < Math.abs(best[0]! * 1000 - at)) best = pair;
    return best && Math.abs(best[0]! * 1000 - at) < 1500 ? round(best[1]! / 1024, 1) : undefined;
  };
  for (const label of ["opened", "opened-after-gc", "loaded", "loaded-after-gc", "returned-to-bottom-after-gc", "stream-start", "stream-end"]) {
    const row = labelled(label);
    if (!row) continue;
    summary[`psRssMb@${label}`] = psNear(row.at);
    if (label.startsWith("stream")) continue;
    summary[`footprintMb@${label}`] = megabytes(row.rss);
    summary[`heapUsedMb@${label}`] = megabytes(row.heapUsed);
    summary[`messagesServed@${label}`] = row.messagesServed;
  }

  // ---- CPU and loop delay over the streaming window ----
  const from = labelled("stream-start");
  const to = labelled("stream-end");
  const cpuPercent = (a: Row, b: Row): number =>
    ((b.cpuUserUs + b.cpuSystemUs - a.cpuUserUs - a.cpuSystemUs) / 1000 / (b.at - a.at)) * 100;
  if (from && to) {
    const during = samples.filter((row) => row.at > from.at && row.at <= to.at);
    const perWindow = during.slice(1).map((row, index) => cpuPercent(during[index]!, row));
    const idle = labelled("idle-start");
    Object.assign(summary, {
      streamSeconds: round((to.at - from.at) / 1000, 2),
      cpuPercentIdleBefore: idle ? round(cpuPercent(idle, from)) : undefined,
      cpuPercentStreamMean: round(cpuPercent(from, to)),
      cpuPercentStreamWorstQuarterSecond: round(quantile(perWindow, 1)),
      shimEmitPercentOfWall: round(((to.shimEmitMs - from.shimEmitMs) / (to.at - from.at)) * 100, 2),
      loopDelayP50Ms: round(median(during.map((row) => row.worstLoopDelayMs))),
      loopDelayWorstMs: round(quantile(during.map((row) => row.worstLoopDelayMs), 1)),
      footprintMbStreamStart: megabytes(from.rss),
      footprintMbStreamEnd: megabytes(to.rss),
      eventsSent: to.emittedEvents - from.emittedEvents,
      eventBytesSent: to.emittedBytes - from.emittedBytes,
    });
  }

  // ---- Pane against what was sent ----
  if (stream) {
    const letter = stream.letter as string;
    const seen = firstSeen[letter] ?? {};
    // Order and schedule checks cover the live part only: up to the pane kept before the final
    // whole text. After that the script pages up through the transcript on purpose.
    const liveEnd = trace.find((row) => row.kind === "capture" && (row.label === "before-ended" || row.label === "before-final"))?.at ?? Infinity;
    const changed = polls.filter((poll) => poll.changed && poll.letters?.[letter] && poll.ended <= liveEnd);
    const unordered = changed.filter((poll) => poll.letters[letter].ordered === false);
    summary.tokensSent = stream.tokens;
    summary.textBytes = stream.textBytes;
    summary.pollsWithStreamText = changed.length;
    // A capture can land while tmux is half way through applying one screen update (a scrolled
    // region shows one line twice). Such a pane is gone by the next poll. What matters is how long a
    // broken order stays: from the first broken poll to the next changed poll that is in order.
    const changedAll = polls.filter((poll) => poll.changed && poll.ended <= liveEnd);
    let brokenRuns = 0;
    let longestBroken = 0;
    let runStart: number | undefined;
    const longFrames: string[] = [];
    let runFrame: string | undefined;
    for (const poll of changedAll) {
      const broken = poll.letters?.[letter]?.ordered === false;
      if (broken && runStart === undefined) {
        runStart = poll.started;
        runFrame = poll.frame;
        brokenRuns++;
      } else if (!broken && runStart !== undefined) {
        const lasted = poll.ended - runStart;
        if (lasted > 60 && runFrame) longFrames.push(runFrame);
        longestBroken = Math.max(longestBroken, lasted);
        runStart = undefined;
      }
    }
    if (runStart !== undefined) {
      longestBroken = Math.max(longestBroken, changedAll.at(-1)!.ended - runStart);
      if (runFrame) longFrames.push(runFrame);
    }
    // The same break (same pair of tokens) staying on screen is real; a different break each poll is tearing.
    const breakSince = new Map<string, { since: number; frame?: string; polls: number }>();
    let mostPollsSameBreak = 0;
    let longestSameBreak = 0;
    let longestSameBreakText: string | undefined;
    let breaksRecorded = false;
    for (const poll of changedAll) {
      const now = new Set<string>(poll.letters?.[letter]?.breaks ?? []);
      if (now.size > 0) breaksRecorded = true;
      for (const [text, entry] of breakSince) {
        if (now.has(text)) {
          entry.polls++;
          mostPollsSameBreak = Math.max(mostPollsSameBreak, entry.polls);
          continue;
        }
        if (poll.ended - entry.since > longestSameBreak) {
          longestSameBreak = poll.ended - entry.since;
          longestSameBreakText = `${text} (${entry.frame ?? "no frame kept"})`;
        }
        breakSince.delete(text);
      }
      for (const text of now)
        if (!breakSince.has(text)) {
          breakSince.set(text, { since: poll.started, frame: poll.frame, polls: 1 });
          mostPollsSameBreak = Math.max(mostPollsSameBreak, 1);
        }
    }
    for (const [text, entry] of breakSince) {
      const lasted = changedAll.at(-1)!.ended - entry.since;
      if (lasted > longestSameBreak) {
        longestSameBreak = lasted;
        longestSameBreakText = `${text} (${entry.frame ?? "no frame kept"}; still on screen at the last change)`;
      }
    }
    if (breaksRecorded) {
      summary.sameBreakMostConsecutiveChangedPolls = mostPollsSameBreak;
      summary.sameBreakLongestMs = round(longestSameBreak);
      summary.sameBreakLongest = longestSameBreakText;
    }
    summary.pollsWithBrokenOrder = unordered.length;
    summary.brokenOrderEpisodes = brokenRuns;
    summary.brokenOrderLongestMs = round(longestBroken);
    summary.brokenOrderFramesOver60Ms = longFrames.slice(0, 12);
    const sendTimes = stream.sendTimes as (number | null)[];
    if (sendTimes.length > 0) {
      const delays: number[] = [];
      let unseen = 0;
      sendTimes.forEach((sent, index) => {
        if (sent === null || sent === undefined) return;
        const visible = seen[String(index + 1)];
        if (visible === undefined) unseen++;
        else delays.push(visible - sent);
      });
      // One marker a second: the token whose send time is the first at or after each whole second.
      const started = stream.stats?.startedAt ?? stream.stats?.first?.startedAt;
      const perSecond: (number | null)[] = [];
      if (started !== undefined) {
        let second = 1;
        sendTimes.forEach((sent, index) => {
          if (sent === null || sent === undefined || sent < started + second * 1000) return;
          const visible = seen[String(index + 1)];
          perSecond.push(visible === undefined ? null : Math.round(visible - sent));
          second = Math.floor((sent - started) / 1000) + 1;
        });
      }
      Object.assign(summary, {
        tokensTimed: delays.length + unseen,
        tokensNeverSeenByPoller: unseen,
        delayP50Ms: round(median(delays)),
        delayP95Ms: round(quantile(delays, 0.95)),
        delayWorstMs: round(quantile(delays, 1)),
        delayNegative: delays.filter((delay) => delay < 0).length,
        secondMarkerDelaysMs: perSecond,
        secondMarkerDelayP50Ms: round(median(perSecond.filter((value): value is number => value !== null))),
        secondMarkerDelayWorstMs: round(quantile(perSecond.filter((value): value is number => value !== null), 1)),
      });
      const stats = stream.stats?.eventsPerSecond ? [stream.stats] : Object.values(stream.stats ?? {});
      const perSecondSent = (stats as Row[]).flatMap((entry) => (entry.eventsPerSecond as number[]).slice(0, -1));
      Object.assign(summary, {
        sentEventsPerSecondMin: quantile(perSecondSent, 0),
        sentEventsPerSecondP50: median(perSecondSent),
        sentEventsPerSecondMax: quantile(perSecondSent, 1),
        worstSendBurst: Math.max(...(stats as Row[]).map((entry) => entry.worstBurst as number)),
      });
    }
    const snapshots = (stream.snapshots as Row[]).filter((snapshot) => snapshot.label !== "final" || stream.kind !== "deltas");
    if (stream.kind === "snapshots" || stream.kind === "mixed") {
      const ends = new Set(snapshots.map((snapshot) => snapshot.tokens));
      const delays: number[] = [];
      let neverShown = 0;
      for (const snapshot of snapshots) {
        // In a mixed run the deltas already drew the final text before the final whole text is sent.
        if (snapshot.tokens === 0 || (stream.kind === "mixed" && snapshot.label === "final")) continue;
        const visible = seen[String(snapshot.tokens)];
        if (visible === undefined) neverShown++;
        else delays.push(visible - snapshot.at);
      }
      Object.assign(summary, {
        wholeTextsSent: snapshots.length,
        wholeTextsWhoseEndWasNeverSeen: neverShown,
        wholeTextDelayP50Ms: round(median(delays)),
        wholeTextDelayP95Ms: round(quantile(delays, 0.95)),
        wholeTextDelayWorstMs: round(quantile(delays, 1)),
        largestWholeTextBytes: Math.max(...snapshots.map((snapshot) => snapshot.bytes)),
      });
      if (stream.kind === "snapshots") {
        // With whole texts only, the last token on screen must be the end of some text that was sent.
        const offSchedule = changed.filter((poll) => !ends.has(poll.letters[letter].max));
        summary.pollsShowingATextNeverSent = offSchedule.length;
        // One such poll between two good ones is a capture taken mid-update; a run of them is not.
        let consecutive = 0;
        let mostConsecutive = 0;
        for (const poll of changed) {
          consecutive = ends.has(poll.letters[letter].max) ? 0 : consecutive + 1;
          mostConsecutive = Math.max(mostConsecutive, consecutive);
        }
        summary.textNeverSentMostConsecutivePolls = mostConsecutive;
        summary.textNeverSentFrames = offSchedule.map((poll) => poll.frame ?? `poll ${poll.poll}`).slice(0, 8);
        // Step panes (slow cadences): each was taken after its whole text; it must end at that text's end.
        const stepMismatches: string[] = [];
        let steps = 0;
        for (const snapshot of snapshots) {
          const step = /^step-(\d+)$/.exec(snapshot.label ?? "");
          const file = step ? join(folder, `step-${step[1]!.padStart(3, "0")}.txt`) : undefined;
          if (!file || !existsSync(file)) continue;
          steps++;
          const numbers = tokensIn(readFileSync(file, "utf8"), letter);
          const last = numbers.at(-1) ?? 0;
          const ordered = numbers.every((number, index) => index === 0 || number === numbers[index - 1]! + 1);
          if (last !== snapshot.tokens || !ordered) stepMismatches.push(`${snapshot.label}: sent up to ${snapshot.tokens}, pane ends at ${last}, ordered ${ordered}`);
        }
        summary.stepPanesChecked = steps;
        summary.stepPaneMismatches = stepMismatches;
      }
    }
    for (const [prefix, key] of [
      ["sweep-before-final", "beforeFinal"],
      ["sweep", "final"],
    ] as const) {
      const sweep = readSweep(folder, prefix, letter, stream.tokens);
      if (!sweep) continue;
      summary[`${key}SweepCaptures`] = sweep.captures;
      summary[`${key}SweepDistinctTokens`] = sweep.distinct;
      summary[`${key}SweepMissing`] = ranges(sweep.missing);
      summary[`${key}SweepOrderBreaks`] = sweep.breaks;
      summary[`${key}SweepComplete`] = sweep.missing.length === 0 && sweep.breaks.length === 0 && sweep.highest === stream.tokens;
    }
    for (const label of ["before-ended", "before-final", "final"]) {
      const file = join(folder, `${label}.txt`);
      if (existsSync(file)) summary[`lastToken@${label}`] = tokensIn(readFileSync(file, "utf8"), letter).at(-1) ?? 0;
    }
  }

  // ---- Memory against messages loaded ----
  if (/^D-(pageup|home)/.test(scenario)) {
    const curve: Array<[number, number, number, number]> = [];
    let nextThreshold = 0;
    for (const row of samples) {
      if (row.messagesServed >= nextThreshold) {
        curve.push([row.messagesServed, megabytes(row.rss)!, megabytes(row.heapUsed)!, psNear(row.at) ?? 0]);
        nextThreshold = (Math.floor(row.messagesServed / 200) + 1) * 200;
      }
    }
    summary.memoryCurveServedFootprintHeapPsRssMb = curve;
    const target = mark("pageup-target") ?? mark("home-all-served");
    const begin = labelled("opened");
    if (target && begin) summary.loadSeconds = round((target.at - begin.at) / 1000, 1);
    summary.keysSent = target?.keysSent;
    summary.pageRequests = samples.at(-1)?.pageRequests;
    summary.stalled = trace.some((row) => row.kind === "pageup-stalled");
    const pagesServed = trace.filter((row) => row.kind === "page").slice(1);
    summary.olderPageBuildMsP50 = round(median(pagesServed.map((row) => row.buildMs)), 2);
    summary.olderPageBytesP50 = median(pagesServed.map((row) => row.bytes));
    summary.olderPageLimits = [...new Set(pagesServed.map((row) => row.limit))];
  }
  writeFileSync(join(folder, "summary.json"), `${JSON.stringify(summary, null, 2)}\n`);
  return summary;
}

const summaries = process.argv.slice(2).map(analyze);
const groups = new Map<string, Row[]>();
for (const summary of summaries) groups.set(summary.scenario, [...(groups.get(summary.scenario) ?? []), summary]);
for (const [scenario, runs] of groups) {
  console.log(`\n## ${scenario} (${runs.length} runs: ${runs.map((run) => run.folder).join(", ")})`);
  const keys = [...new Set(runs.flatMap((run) => Object.keys(run)))].filter((key) => !["scenario", "folder"].includes(key));
  for (const key of keys) {
    const values = runs.map((run) => run[key]);
    if (values.every((value) => typeof value === "number")) {
      const numbers = values as number[];
      console.log(`${key}: median ${median(numbers)} | worst ${Math.max(...numbers)} | runs ${numbers.join(", ")}`);
    } else {
      console.log(`${key}: ${values.map((value) => JSON.stringify(value)).join(" | ")}`);
    }
  }
}
