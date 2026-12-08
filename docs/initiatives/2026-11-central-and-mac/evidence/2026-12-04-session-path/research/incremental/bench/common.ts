// Shared made-up data, workload pacing and statistics. Not counted in any implementation's lines of code.
export type Item = { id: string; sessionId: string; seq: number; text: string }
export type Session = { id: string; project: string; lastActivity: number; status: 'running' | 'waiting' | 'idle'; title: string }

export interface V2View { load(items: Item[]): void; insert(item: Item): void; update(item: Item): void; window(): Item[] }
export interface V3View { load(sessions: Session[]): void; update(s: Session): void; view(): Session[] }

let seed = 42
export function rand() { seed = (seed * 1103515245 + 12345) & 0x7fffffff; return seed / 0x7fffffff }
const LOREM = 'lorem ipsum dolor sit amet consectetur adipiscing elit sed do eiusmod tempor incididunt ut labore et dolore magna aliqua '.repeat(20)
export function text(n: number, salt: number) { const start = salt % 100; return LOREM.slice(start, start + n) + ' #' + salt }

export function makeItems(count: number): Item[] {
  const out: Item[] = []
  for (let i = 0; i < count; i++) out.push({ id: 'item-' + i, sessionId: 'session-1', seq: i, text: text(300 + Math.floor(rand() * 500), i) })
  return out
}
const STATUSES = ['running', 'waiting', 'idle'] as const
export function makeSessions(count: number, projects: number): Session[] {
  const out: Session[] = []
  for (let i = 0; i < count; i++) out.push({ id: 'sess-' + i, project: 'proj-' + (i % projects), lastActivity: Math.floor(rand() * 1_000_000), status: STATUSES[i % 3], title: text(60, i) })
  return out
}
export function randomStatus() { return STATUSES[Math.floor(rand() * 3)] }

export function stats(samples: number[]) {
  const s = [...samples].sort((a, b) => a - b)
  const q = (p: number) => s[Math.min(s.length - 1, Math.floor(p * s.length))]
  return { n: s.length, median_ms: q(0.5), p99_ms: q(0.99), max_ms: s[s.length - 1] }
}

// Runs `streams` in real time: each stream fires `rate` times a second for `seconds`. Each call is timed.
export async function paced(seconds: number, streams: { rate: number; fn: (i: number) => void }[]) {
  const samples: number[] = []
  const done = streams.map(() => 0)
  const t0 = performance.now()
  await new Promise<void>((resolve) => {
    const tick = setInterval(() => {
      const elapsed = (performance.now() - t0) / 1000
      const end = elapsed >= seconds
      const at = Math.min(elapsed, seconds)
      streams.forEach((st, k) => {
        const due = Math.floor(at * st.rate)
        while (done[k] < due) {
          const a = performance.now(); st.fn(done[k]); samples.push(performance.now() - a); done[k]++
        }
      })
      if (end) { clearInterval(tick); resolve() }
    }, 5)
  })
  return samples
}
