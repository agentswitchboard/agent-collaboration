// Part B: reading a page of history on the near computer. Bun + bun:sqlite. Made-up items only.
// Usage: bun bench.ts gen <db>            build items + SQLite file
//        bun bench.ts warm <db> <rep>     memory + warm SQLite reads (one process)
//        bun bench.ts cold <db> <sess> <which> <pos>   one first read in a fresh process
//        bun bench.ts write <db> <rep>    keep one item current at the live rate
import { Database } from "bun:sqlite";

const SESSIONS: Record<number, number> = { 1: 378, 2: 10206 };
const PAGE = 20;

function rng(seed: number) {
  let s = seed >>> 0;
  return () => {
    s = (s + 0x6d2b79f5) >>> 0;
    let t = s;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}
function filler(tag: string, n: number): string {
  let out = "";
  let i = 0;
  while (out.length < n) out += `${tag} line ${String(i++).padStart(5, "0")} filler filler filler filler\n`;
  return out.slice(0, n);
}
// median ~0.5 KB text (lognormal, sigma 0.6); every third item also carries a tool output of
// 1..50 KiB, log-uniform (mean ~12.5 KiB), so 20 items come to roughly 100 KB.
function makeItems(session: number, n: number) {
  const r = rng(session * 7919);
  const items: { session: number; pos: number; body: string }[] = [];
  for (let pos = 0; pos < n; pos++) {
    const u1 = Math.max(r(), 1e-12), u2 = r();
    const z = Math.sqrt(-2 * Math.log(u1)) * Math.cos(2 * Math.PI * u2);
    const textLen = Math.min(4000, Math.max(40, Math.round(500 * Math.exp(0.6 * z))));
    const obj: any = { id: `s${session}-i${pos}`, role: pos % 2 ? "assistant" : "user", text: filler(`item ${pos}`, textLen) };
    if (pos % 3 === 2) obj.tool_output = filler(`tool ${pos}`, Math.round(1024 * Math.exp(r() * Math.log(50))));
    items.push({ session, pos, body: JSON.stringify(obj) });
  }
  return items;
}
function stats(xs: number[]) {
  const s = [...xs].sort((a, b) => a - b);
  const q = (p: number) => s[Math.min(s.length - 1, Math.floor(p * s.length))];
  return { n: s.length, median: q(0.5), p99: q(0.99), max: s[s.length - 1], min: s[0] };
}
const ms = (ns: number) => ns / 1e6;
const out = (o: any) => console.log(JSON.stringify(o));

const [cmd, db, a3, a4, a5] = process.argv.slice(2);

if (cmd === "gen") {
  const d = new Database(db, { create: true });
  d.exec("PRAGMA journal_mode=WAL;");
  d.exec("CREATE TABLE IF NOT EXISTS items(session INTEGER NOT NULL, pos INTEGER NOT NULL, body TEXT NOT NULL, PRIMARY KEY(session,pos));");
  const ins = d.prepare("INSERT INTO items(session,pos,body) VALUES (?,?,?)");
  for (const [s, n] of Object.entries(SESSIONS)) {
    const items = makeItems(+s, n);
    d.transaction(() => { for (const it of items) ins.run(it.session, it.pos, it.body); })();
    const sizes = items.map((i) => i.body.length);
    const pages: number[] = [];
    for (let p = 0; p + PAGE <= n; p += PAGE) pages.push(sizes.slice(p, p + PAGE).reduce((x, y) => x + y, 0));
    out({ k: "gen", session: +s, items: n, item_bytes: stats(sizes), page20_bytes: stats(pages), total_bytes: sizes.reduce((x, y) => x + y, 0) });
  }
  d.exec("PRAGMA wal_checkpoint(TRUNCATE);");
  d.close();
}

if (cmd === "warm") {
  const rep = +a3;
  const r = rng(1000 + rep);
  const ITER = 2000;
  // memory: arrays of parsed objects, as a client would hold them
  for (const [s, n] of Object.entries(SESSIONS)) {
    const objs = makeItems(+s, n).map((i) => JSON.parse(i.body));
    for (const which of ["newest", "at"]) {
      const tSlice: number[] = [], tJson: number[] = [];
      let bytes = 0;
      for (let i = 0; i < ITER; i++) {
        const pos = which === "newest" ? n - PAGE : Math.floor(r() * (n - PAGE));
        const t0 = Bun.nanoseconds();
        const page = objs.slice(pos, pos + PAGE);
        const t1 = Bun.nanoseconds();
        const enc = JSON.stringify(page);
        const t2 = Bun.nanoseconds();
        tSlice.push(ms(t1 - t0)); tJson.push(ms(t2 - t0)); bytes += enc.length;
      }
      out({ k: "mem", rep, session: +s, items: n, which, slice_ms: stats(tSlice), slice_plus_json_ms: stats(tJson), mean_page_bytes: Math.round(bytes / ITER) });
    }
  }
  // SQLite, warm: one connection, prepared statements, repeated reads
  const d = new Database(db, { readonly: true });
  const qNew = d.prepare("SELECT pos, body FROM items WHERE session=? ORDER BY pos DESC LIMIT 20");
  const qAt = d.prepare("SELECT pos, body FROM items WHERE session=? AND pos>=? ORDER BY pos LIMIT 20");
  for (const [s, n] of Object.entries(SESSIONS)) {
    for (const which of ["newest", "at"]) {
      const t: number[] = [];
      let bytes = 0;
      for (let i = 0; i < ITER; i++) {
        const pos = Math.floor(r() * (n - PAGE));
        const t0 = Bun.nanoseconds();
        const rows: any[] = which === "newest" ? qNew.all(+s) : qAt.all(+s, pos);
        const t1 = Bun.nanoseconds();
        t.push(ms(t1 - t0));
        for (const row of rows) bytes += row.body.length;
        if (rows.length !== PAGE) throw new Error("short page");
      }
      out({ k: "sqlite_warm", rep, session: +s, items: n, which, read_ms: stats(t), mean_page_bytes: Math.round(bytes / ITER) });
    }
  }
  d.close();
}

if (cmd === "cold") {
  // fresh process: time to open the file, prepare, and read the first page; then the same read again
  const s = +a3, which = a4, pos = +a5;
  const t0 = Bun.nanoseconds();
  const d = new Database(db);
  const q = which === "newest"
    ? d.prepare("SELECT pos, body FROM items WHERE session=? ORDER BY pos DESC LIMIT 20")
    : d.prepare("SELECT pos, body FROM items WHERE session=? AND pos>=? ORDER BY pos LIMIT 20");
  const t1 = Bun.nanoseconds();
  const rows: any[] = which === "newest" ? q.all(s) : q.all(s, pos);
  const t2 = Bun.nanoseconds();
  const rows2: any[] = which === "newest" ? q.all(s) : q.all(s, pos);
  const t3 = Bun.nanoseconds();
  if (rows.length !== PAGE || rows2.length !== PAGE) throw new Error("short page");
  out({ k: "sqlite_cold", session: s, which, pos, open_prepare_ms: ms(t1 - t0), first_read_ms: ms(t2 - t1), open_to_page_ms: ms(t2 - t0), second_read_ms: ms(t3 - t2),
        page_bytes: rows.reduce((x, r) => x + r.body.length, 0) });
}

if (cmd === "write") {
  // one item changing at the live rate; per-change transaction vs one transaction every 100 ms
  const rep = +a3;
  const secs = 5;
  const d = new Database(db);
  d.exec("PRAGMA journal_mode=WAL;");
  const upd = d.prepare("UPDATE items SET body=? WHERE session=? AND pos=?");
  const ins = d.prepare("INSERT OR REPLACE INTO items(session,pos,body) VALUES (?,?,?)");
  const qNew = d.prepare("SELECT pos, body FROM items WHERE session=? ORDER BY pos DESC LIMIT 20");
  const configs: [number, number, string, string][] = [];
  for (const sync of ["NORMAL", "FULL", "FULL+fullfsync"]) for (const [rate, piece] of [[47, 23], [363, 5]]) for (const txn of ["per_change", "batch100ms"]) configs.push([rate, piece, txn, sync]);
  // rotate order per repeat so no config always runs first
  const rot = rep % configs.length;
  const order = configs.slice(rot).concat(configs.slice(0, rot));
  for (const [rate, piece, txn, sync] of order) {
    d.exec(`PRAGMA synchronous=${sync.startsWith("FULL") ? "FULL" : "NORMAL"};`);
    d.exec(`PRAGMA fullfsync=${sync.endsWith("fullfsync") ? "ON" : "OFF"};`);
    d.exec(`PRAGMA checkpoint_fullfsync=${sync.endsWith("fullfsync") ? "ON" : "OFF"};`);
    const pos = 100000 + rep; // a new item appended to session 1
    let text = filler("live", 400);
    ins.run(1, pos, JSON.stringify({ id: "live", role: "assistant", text }));
    d.exec("PRAGMA wal_checkpoint(TRUNCATE);");
    const walPath = db + "-wal";
    const commit: number[] = [], readDuring: number[] = [];
    let busy = 0, changes = 0, pending: string[] = [];
    const period = 1000 / rate;
    const start = performance.now();
    let next = start, lastBatch = start, lastRead = start, walMax = 0;
    const tx = d.transaction((bodies: string[]) => { for (const b of bodies) upd.run(b, 1, pos); });
    while (performance.now() - start < secs * 1000) {
      const now = performance.now();
      if (now >= next) {
        text += filler("p", piece);
        const body = JSON.stringify({ id: "live", role: "assistant", text });
        changes++;
        next += period;
        if (txn === "per_change") {
          const t0 = Bun.nanoseconds(); upd.run(body, 1, pos); const dt = ms(Bun.nanoseconds() - t0);
          commit.push(dt); busy += dt;
        } else pending.push(body);
      }
      if (txn === "batch100ms" && now - lastBatch >= 100 && pending.length) {
        const t0 = Bun.nanoseconds(); tx(pending); const dt = ms(Bun.nanoseconds() - t0);
        commit.push(dt); busy += dt; pending = []; lastBatch = now;
      }
      if (now - lastRead >= 200) {
        const t0 = Bun.nanoseconds(); const rows = qNew.all(1); readDuring.push(ms(Bun.nanoseconds() - t0));
        if (rows.length !== PAGE) throw new Error("short");
        lastRead = now;
      }
      try { walMax = Math.max(walMax, Bun.file(walPath).size); } catch {}
      const wait = Math.min(next, txn === "batch100ms" ? lastBatch + 100 : next) - performance.now();
      if (wait > 1) await Bun.sleep(Math.min(wait, 5));
    }
    const elapsed = (performance.now() - start) / 1000;
    out({ k: "write", rep, rate, piece_bytes: piece, txn, synchronous: sync, secs: +elapsed.toFixed(2), changes, commits: commit.length,
          final_item_bytes: text.length, commit_ms: stats(commit), busy_ms_per_s: +(busy / elapsed).toFixed(3),
          newest_read_during_ms: stats(readDuring), wal_max_bytes: walMax });
    d.exec(`DELETE FROM items WHERE session=1 AND pos=${pos};`);
  }
  d.close();
}
