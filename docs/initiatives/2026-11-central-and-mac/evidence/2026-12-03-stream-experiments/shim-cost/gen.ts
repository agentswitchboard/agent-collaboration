// Synthetic item generator. Fixed seed. All content is random filler words.
export function mulberry32(seed: number) {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}
type Q = [number, number][];
const ITEM_TOOL_Q: Q = [[0, 300], [.25, 1400], [.5, 3300], [.75, 4600], [.9, 8000], [.97, 20000], [.99, 60000], [.999, 150000], [1, 235000]];
const TEXT_Q: Q = [[0, 5], [.25, 60], [.5, 167], [.75, 700], [.9, 2100], [.99, 4300], [.999, 12000], [1, 25900]];
function sample(q: Q, u: number): number {
  for (let i = 1; i < q.length; i++) {
    if (u <= q[i][0]) {
      const [p0, s0] = q[i - 1], [p1, s1] = q[i];
      const f = (u - p0) / (p1 - p0);
      return Math.round(Math.exp(Math.log(s0) + f * (Math.log(s1) - Math.log(s0))));
    }
  }
  return q[q.length - 1][1];
}
const syl = ["ka", "lo", "mi", "ra", "te", "su", "no", "vi", "pe", "da", "gu", "ba"];
function buildPool(): string {
  const r = mulberry32(12345);
  const parts: string[] = [];
  let len = 0;
  while (len < 1_000_000) {
    let w = "";
    const n = 1 + Math.floor(r() * 3);
    for (let i = 0; i < n; i++) w += syl[Math.floor(r() * syl.length)];
    w += r() < 0.03 ? "\n" : " ";
    parts.push(w);
    len += w.length;
  }
  return parts.join("");
}
const POOL = buildPool();
export function filler(rng: () => number, n: number): string {
  if (n <= 0) return "";
  const out: string[] = [];
  let left = n;
  while (left > 0) {
    const take = Math.min(left, POOL.length - 1000);
    const off = Math.floor(rng() * 999);
    out.push(POOL.slice(off, off + take));
    left -= take;
  }
  return out.join("");
}
export type Kind = "user" | "assistant" | "reasoning" | "tool";
export function makeItem(rng: () => number, idx: number): any {
  const id = "itm_" + String(idx).padStart(8, "0");
  const base = {
    id, sessionID: "ses_000000000001", messageID: "msg_" + String(Math.floor(idx / 2)).padStart(8, "0"),
    time: { start: 1764800000000 + idx * 1000, end: 1764800000000 + idx * 1000 + 700 },
  };
  const k = rng();
  const kind: Kind = k < 0.1 ? "user" : k < 0.45 ? "assistant" : k < 0.6 ? "reasoning" : "tool";
  if (kind === "tool") {
    const target = sample(ITEM_TOOL_Q, rng());
    const item: any = { ...base, type: "tool", tool: "bash", callID: "call_" + idx,
      state: { status: "completed", input: { command: filler(rng, 40 + Math.floor(rng() * 120)).replace(/\n/g, " ") }, output: "", title: "run step", metadata: { exit: 0, truncated: false } } };
    const overhead = JSON.stringify(item).length;
    item.state.output = filler(rng, Math.max(0, target - overhead));
    return item;
  }
  const t = sample(TEXT_Q, rng());
  return { ...base, type: kind === "reasoning" ? "reasoning" : "text", role: kind === "user" ? "user" : "assistant", text: filler(rng, t) };
}
export function makeItemJson(rng: () => number, idx: number): string {
  return JSON.stringify(makeItem(rng, idx));
}
export function convertItem(item: any): any {
  const content: any[] = item.type === "tool"
    ? [{ type: "tool_use", id: item.callID, name: item.tool, input: item.state.input },
       { type: "tool_result", tool_use_id: item.callID, content: [{ type: "text", text: item.state.output }] }]
    : [{ type: item.type === "reasoning" ? "thinking" : "text", text: item.text }];
  return {
    uuid: item.id, session_id: item.sessionID, parent_uuid: item.messageID,
    role: item.role ?? (item.type === "tool" ? "tool" : "assistant"), kind: item.type,
    created_at: item.time.start, completed_at: item.time.end, content,
    usage: { input_tokens: 0, output_tokens: 0, cache_read_input_tokens: 0, cache_creation_input_tokens: 0 },
  };
}
export const SEED = 20261203;
export function pct(a: number[], p: number) { const s = [...a].sort((x, y) => x - y); return s[Math.min(s.length - 1, Math.floor(p * s.length))]; }
export const median = (a: number[]) => pct(a, 0.5);
if (import.meta.main) {
  const rng = mulberry32(SEED);
  const N = 10206;
  const sizes: number[] = [], textSizes: number[] = [];
  let total = 0;
  const kinds: Record<string, number> = {};
  for (let i = 0; i < N; i++) {
    const it = makeItem(rng, i);
    const s = JSON.stringify(it).length;
    sizes.push(s); total += s;
    kinds[it.type + (it.role ? ":" + it.role : "")] = (kinds[it.type + (it.role ? ":" + it.role : "")] ?? 0) + 1;
    if (it.type === "text" && it.role === "assistant") textSizes.push(it.text.length);
  }
  const row = (n: string, a: number[]) => `| ${n} | ${a.length} | ${pct(a, .5)} | ${pct(a, .9)} | ${pct(a, .99)} | ${Math.max(...a)} |`;
  console.log("| series | n | median | p90 | p99 | max |\n|---|---|---|---|---|---|");
  console.log(row("item JSON bytes", sizes));
  console.log(row("assistant text bytes", textSizes));
  console.log(`total JSON bytes for ${N} items: ${total} (mean ${Math.round(total / N)}); kinds: ${JSON.stringify(kinds)}`);
  console.log("first 378 items total bytes:", sizes.slice(0, 378).reduce((a, b) => a + b, 0), " first 2000:", sizes.slice(0, 2000).reduce((a, b) => a + b, 0));
}
