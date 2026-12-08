import { mulberry32, makeItemJson, makeItem, convertItem, filler, SEED, median, pct } from "./gen";
import os from "node:os";

const [cmd, ...args] = process.argv.slice(2);
const RUNS = 7; // measured runs after 1 discarded warm-up run
const ns = () => Number(process.hrtime.bigint());
const fmtUs = (n: number) => (n / 1000).toFixed(n < 10000 ? 2 : 1);
const load = () => os.loadavg().map((x) => x.toFixed(2)).join(" ");

/** run fn(iterations) once as warm-up, then RUNS times; returns per-op ns for each run */
function perOp(iters: number, fn: (i: number) => void): number[] {
  for (let i = 0; i < iters; i++) fn(i);
  const out: number[] = [];
  for (let r = 0; r < RUNS; r++) {
    const t0 = ns();
    for (let i = 0; i < iters; i++) fn(i + r * iters);
    out.push((ns() - t0) / iters);
  }
  return out;
}
const summ = (a: number[]) => ({ med: median(a), worst: Math.max(...a) });

function buildSession(n: number) {
  const rng = mulberry32(SEED);
  const arr: any[] = [];
  const map = new Map<string, number>();
  for (let i = 0; i < n; i++) { const o = JSON.parse(makeItemJson(rng, i)); map.set(o.id, arr.length); arr.push(o); }
  return { arr, map };
}

if (cmd === "mem-child") {
  const [mode, nStr] = args; const n = +nStr;
  Bun.gc(true); Bun.gc(true);
  const b = process.memoryUsage();
  const rng = mulberry32(SEED);
  const arr: any[] = []; const map = new Map<string, number>();
  let jsonBytes = 0;
  for (let i = 0; i < n; i++) {
    const s = makeItemJson(rng, i);
    if (mode === "parsed") { const o = JSON.parse(s); map.set(o.id, arr.length); arr.push(o); jsonBytes += s.length; }
    else if (mode === "raw") { map.set("itm_" + String(i).padStart(8, "0"), arr.length); arr.push(s); jsonBytes += s.length; }
    else { const o = JSON.parse(s); map.set(o.id, arr.length); arr.push(o); jsonBytes += s.length; if (arr.length > 200) { const old = arr.shift(); map.delete(old.id); jsonBytes -= JSON.stringify(old).length; } }
  }
  Bun.gc(true); Bun.gc(true);
  const a = process.memoryUsage();
  console.log(JSON.stringify({ heap: a.heapUsed - b.heapUsed, rss: a.rss - b.rss, held: arr.length, jsonBytes }));
  void arr; void map;
}

if (cmd === "mem") {
  console.log(`load before: ${load()}`);
  console.log("| items | representation | heapUsed MB (med / worst) | RSS MB (med / worst) | JSON bytes of what is held (MB) |\n|---|---|---|---|---|");
  for (const n of [378, 2000, 10206]) for (const mode of ["parsed", "raw", "window200"]) {
    const res: any[] = [];
    for (let r = 0; r < RUNS + 1; r++) {
      const p = Bun.spawnSync(["/opt/homebrew/bin/bun", import.meta.path, "mem-child", mode, String(n)]);
      if (r > 0) res.push(JSON.parse(p.stdout.toString()));
    }
    const h = res.map((x) => x.heap / 1e6), s = res.map((x) => x.rss / 1e6);
    console.log(`| ${n} | ${mode} (${res[0].held} held) | ${median(h).toFixed(1)} / ${Math.max(...h).toFixed(1)} | ${median(s).toFixed(1)} / ${Math.max(...s).toFixed(1)} | ${(res[0].jsonBytes / 1e6).toFixed(2)} |`);
  }
  console.log(`load after: ${load()}`);
}

if (cmd === "page") {
  console.log(`load before: ${load()}`);
  console.log("| session items | page size | µs per page (med / worst of 7 runs) | pages/s (med) | mean output KB |\n|---|---|---|---|---|");
  for (const n of [378, 2000, 10206]) {
    const { arr } = buildSession(n);
    for (const page of [20, 200]) {
      let outBytes = 0, cnt = 0;
      const build = (i: number) => {
        const end = arr.length - (i % 50); // rotate the window over the newest 50 positions
        const items = arr.slice(Math.max(0, end - page), end).map(convertItem);
        const s = JSON.stringify({ items, next_cursor: items[0]?.uuid ?? null });
        outBytes += s.length; cnt++;
        return s;
      };
      const r = summ(perOp(page === 20 ? 300 : 60, build));
      console.log(`| ${n} | ${page} | ${fmtUs(r.med)} / ${fmtUs(r.worst)} | ${Math.round(1e9 / r.med)} | ${(outBytes / cnt / 1024).toFixed(1)} |`);
    }
  }
  console.log(`load after: ${load()}`);
}

function makeFrames(size: number, ids: string[], count: number, newEvery = 8): string[] {
  const rng = mulberry32(SEED + size);
  const frames: string[] = [];
  for (let i = 0; i < count; i++) {
    const id = i % newEvery === 0 ? "itm_new_" + i : ids[Math.floor(rng() * ids.length)];
    const f = { type: "item.updated", item: { id, sessionID: "ses_000000000001", type: "text", role: "assistant", time: { start: 1, end: 2 }, text: "" } };
    const over = JSON.stringify(f).length;
    f.item.text = filler(rng, Math.max(0, size - over)).replace(/\n/g, " ");
    frames.push(JSON.stringify(f));
  }
  return frames;
}

if (cmd === "update") {
  console.log(`load before: ${load()}`);
  console.log("| frame bytes (actual) | µs per update (med / worst) | updates/s one core (med / worst-run) | of which JSON.parse µs (med) |\n|---|---|---|---|");
  const { arr, map } = buildSession(2000);
  const ids = arr.map((x) => x.id);
  for (const size of [100, 4096, 51200]) {
    const frames = makeFrames(size, ids, 256);
    // JSON.parse alone, for attribution
    const parseOnly = summ(perOp(2000, (i) => { JSON.parse(frames[i % 256]); }));
    const apply = (i: number) => {
      const frame = JSON.parse(frames[i % 256]);
      const item = frame.item;
      const idx = map.get(item.id);
      if (idx === undefined) { map.set(item.id, arr.length); arr.push(item); } else arr[idx] = item;
      const evs: any[] = [{ type: "message.updated", id: item.id, role: item.role, time: item.time }];
      if (i % 3 !== 0) evs.push({ type: "content.delta", id: item.id, delta: item.text.slice(-64) });
      if (i % 3 === 2) evs.push({ type: "session.status", status: "busy" });
      let bytes = 0;
      for (const e of evs) bytes += JSON.stringify(e).length;
      return bytes;
    };
    const r = summ(perOp(2000, apply));
    console.log(`| ${frames[1].length} | ${fmtUs(r.med)} / ${fmtUs(r.worst)} | ${Math.round(1e9 / r.med)} / ${Math.round(1e9 / r.worst)} | ${fmtUs(parseOnly.med)} |`);
  }
  console.log(`load after: ${load()}`);
}

if (cmd === "tail") {
  console.log(`load before: ${load()}`);
  console.log("| text size | method | ns per op (med / worst) |\n|---|---|---|");
  const POOLN = 64;
  for (const size of [1024, 26 * 1024, 235 * 1024]) {
    const rng = mulberry32(SEED + size);
    const pairs: [string, string][] = [];
    const frames: string[] = [], tailFrames: string[] = [];
    for (let i = 0; i < POOLN; i++) {
      const prev = filler(rng, size).replace(/\n/g, " ");
      const tail = "abcde";
      // round-trip through JSON so strings are flat and distinct allocations, like strings off the wire
      const p = JSON.parse(JSON.stringify(prev)), n = JSON.parse(JSON.stringify(prev + tail));
      pairs.push([p, n]);
      frames.push(JSON.stringify({ id: "x", text: prev + tail }));
      tailFrames.push(JSON.stringify({ id: "x", delta: tail }));
    }
    const iters = size > 100000 ? 2000 : 20000;
    let sink = 0;
    const rows: [string, number[]][] = [
      ["tail = whole.startsWith(prev) ? whole.slice(prev.length) : null (verified prefix)", perOp(iters, (i) => { const [p, n] = pairs[i % POOLN]; const t = n.startsWith(p) ? n.slice(p.length) : null; sink += t!.length; })],
      ["tail = whole.slice(prev.length) (length only, unverified)", perOp(iters, (i) => { const [p, n] = pairs[i % POOLN]; sink += n.slice(p.length).length; })],
      ["verify only last 64 chars of prev, then slice (cheap guard)", perOp(iters, (i) => { const [p, n] = pairs[i % POOLN]; const L = p.length; sink += n.slice(L - 64, L) === p.slice(L - 64) ? n.slice(L).length : -1; })],
      ["stream already sends tail: read delta field (no diff)", perOp(iters, (i) => { sink += tailFrames.length + i % 2; })],
    ];
    for (const [name, a] of rows) { const r = summ(a); console.log(`| ${size} | ${name} | ${r.med.toFixed(0)} / ${r.worst.toFixed(0)} |`); }
    // end-to-end including the parse of the incoming frame
    const wholeParse = summ(perOp(iters, (i) => { const f = JSON.parse(frames[i % POOLN]); sink += f.text.length; }));
    const tailParse = summ(perOp(iters, (i) => { const f = JSON.parse(tailFrames[i % POOLN]); sink += f.delta.length; }));
    console.log(`| ${size} | JSON.parse of whole-text frame (${frames[0].length} B) | ${wholeParse.med.toFixed(0)} / ${wholeParse.worst.toFixed(0)} |`);
    console.log(`| ${size} | JSON.parse of delta-only frame (${tailFrames[0].length} B) | ${tailParse.med.toFixed(0)} / ${tailParse.worst.toFixed(0)} |`);
    if (sink === -1) console.log(sink);
  }
  console.log(`load after: ${load()}`);
}

if (cmd === "sustained") {
  const rate = +args[0], seconds = +args[1], variant = args[2]; // whole | tail
  const total = rate * seconds, TICK = 10;
  const store = new Map<string, any>(); store.set("prt_1", { id: "prt_1", text: "" });
  let sent = 0, text = "", parsedBytes = 0, eventBytes = 0, producerNs = 0, consumerNs = 0, maxBacklog = 0;
  const late: number[] = []; const bodyMs: number[] = [];
  const loadBefore = load();
  const start = performance.now();
  const piece = "abcde";
  await new Promise<void>((resolve) => {
    const tick = (scheduled: number) => {
      const now = performance.now();
      late.push(now - scheduled);
      const due = Math.min(total, Math.floor(((now - start) / 1000) * rate));
      maxBacklog = Math.max(maxBacklog, due - sent);
      while (sent < due) {
        if (performance.now() - start >= seconds * 1000) break;
        const t0 = ns();
        text += piece;
        const frame = variant === "whole"
          ? `{"type":"part.updated","id":"prt_1","text":"${text}"}`
          : `{"type":"part.delta","id":"prt_1","delta":"${piece}"}`;
        frame.charCodeAt(frame.length - 1); // force rope flatten on the producer side
        const t1 = ns();
        const f = JSON.parse(frame);
        parsedBytes += frame.length;
        const cur = store.get("prt_1");
        let delta: string;
        if (variant === "whole") { const prev: string = cur.text; delta = f.text.startsWith(prev) ? f.text.slice(prev.length) : f.text; cur.text = f.text; }
        else { delta = f.delta; cur.text += delta; }
        const evs: any[] = [{ type: "message.updated", id: "prt_1" }, { type: "content.delta", id: "prt_1", delta }];
        if (sent % 50 === 0) evs.push({ type: "session.status", status: "busy" });
        for (const e of evs) eventBytes += JSON.stringify(e).length;
        const t2 = ns();
        producerNs += t1 - t0; consumerNs += t2 - t1;
        sent++;
      }
      bodyMs.push(performance.now() - now);
      const elapsed = performance.now() - start;
      if (sent >= total || elapsed >= seconds * 1000) return resolve();
      const next = scheduled + TICK;
      setTimeout(() => tick(next), Math.max(0, next - performance.now()));
    };
    setTimeout(() => tick(performance.now() + TICK), TICK);
  });
  const wall = performance.now() - start;
  console.log(JSON.stringify({
    rate, variant, seconds, wallSec: +(wall / 1000).toFixed(2), scheduled: total, processed: sent, finalTextBytes: text.length,
    bytesParsed: parsedBytes, MBparsed: +(parsedBytes / 1e6).toFixed(1), eventBytes,
    consumerCpuSec: +(consumerNs / 1e9).toFixed(2), producerCpuSec: +(producerNs / 1e9).toFixed(2),
    consumerBusyPct: +((consumerNs / 1e6 / wall) * 100).toFixed(1), maxBacklogUpdates: maxBacklog,
    tickBodyMs: { p50: +pct(bodyMs, .5).toFixed(2), p99: +pct(bodyMs, .99).toFixed(2), max: +Math.max(...bodyMs).toFixed(2) }, tickLateMs: { p50: +pct(late, .5).toFixed(2), p99: +pct(late, .99).toFixed(2), max: +Math.max(...late).toFixed(2) },
    loadBefore, loadAfter: load(), rssMB: Math.round(process.memoryUsage().rss / 1e6), cpuUserSec: +(process.cpuUsage().user / 1e6).toFixed(1), cpuSysSec: +(process.cpuUsage().system / 1e6).toFixed(1),
  }));
}
