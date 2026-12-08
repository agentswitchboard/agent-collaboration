import assert from "node:assert/strict"
import { LocalEventStream, assistant, event, text, user, type Msg } from "../round3/wire-fixture"

export const sessionID = "ses_probeA0001"
export const tailID = "msg_live"
export const firstMarker = "TRUE-FIRST-0000"
export const pageRows = 20
export const lastPage = 99
const media = new TextEncoder()
const sourceRows = Array.from({ length: (lastPage + 1) * pageRows - 1 }, (_, index) => user(`msg_hist_${String(index).padStart(4, "0")}`, index === 0 ? firstMarker : `HIST-${String(index).padStart(4, "0")}`, index + 1))
const initialTail = assistant(tailID, [text("TAIL-FIXTURE ")])
const allRows = [...sourceRows, initialTail]

export interface HistoricalPage { readonly index: number; readonly rows: readonly Msg[]; readonly bytes: number }
export const pages: readonly HistoricalPage[] = Array.from({ length: lastPage + 1 }, (_, index) => {
  const end = allRows.length - index * pageRows
  const rows = allRows.slice(end - pageRows, end)
  const target = index === 0 ? 37_505 : index % 17 === 0 ? 137_000 : 18_000 + (index * 11_093 % 30_000)
  // The benchmark represents settled transcript records plus opaque provider metadata. Keep the visible labels short so the real scroll controls are exercised reproducibly.
  const count = media.encode(JSON.stringify(rows)).length
  rows[0] = { ...rows[0], metadata: { fixture: "x".repeat(Math.max(0, target - count - 26)) } }
  return { index, rows, bytes: media.encode(JSON.stringify(rows)).length }
})

export type Mode = "demand" | "ahead1" | "ahead3" | "ahead10" | "resident" | "horizon" | "edge"
export const modes: readonly Mode[] = ["demand", "ahead1", "ahead3", "ahead10", "resident", "horizon", "edge"]
export type ProfileName = "phone" | "fast"
export type BulkPolicy = "full" | "cap"
export const profiles = { phone: { bytesPerSecond: 256 * 1024, rtt: 300 }, fast: { bytesPerSecond: 1024 * 1024, rtt: 50 } }
export interface WirePage { readonly index: number; readonly start: number; readonly finish: number; readonly arrive: number; readonly bytes: number }

export class RateLink {
  private nextBulk = 0
  private nextLive = 0
  private closed = false
  private readonly timers = new Set<ReturnType<typeof setTimeout>>()
  public readonly scheduled: WirePage[] = []
  public readonly origin = performance.now()
  public readonly bytesPerSecond: number
  public readonly bulkRate: number
  public readonly rtt: number

  constructor(profile: ProfileName, private readonly policy: BulkPolicy, private readonly pipelineChunks = 16 * 1024) {
    this.rtt = profiles[profile].rtt
    this.bytesPerSecond = profiles[profile].bytesPerSecond
    this.bulkRate = this.bytesPerSecond * (policy === "cap" ? 2 / 3 : 1)
  }

  now(): number { return performance.now() - this.origin }

  private later(when: number, action: () => void): void {
    if (this.closed) return
    const timer = setTimeout(() => { this.timers.delete(timer); if (!this.closed) action() }, Math.max(0, when - this.now()))
    this.timers.add(timer)
  }

  fetch(page: HistoricalPage, receive: (record: WirePage) => void): void {
    const start = Math.max(this.now() + this.rtt / 2, this.nextBulk)
    const finish = start + page.bytes * 1000 / this.bulkRate
    const record = { index: page.index, start, finish, arrive: finish + this.rtt / 2, bytes: page.bytes }
    this.nextBulk = finish
    this.scheduled.push(record)
    this.later(record.arrive, () => receive(record))
  }

  live(bytes: number, receive: () => void): void {
    const now = this.now()
    const active = this.scheduled.find((entry) => entry.start <= now && now < entry.finish)
    const quantum = this.pipelineChunks * 1000 / this.bulkRate
    // Uncapped traffic shares a non-preemptible admitted bulk quantum. The cap dedicates the other third to live. This deliberately contains no congestion or retransmission model.
    const ready = this.policy === "full" && active ? Math.min(active.finish, active.start + Math.ceil((now - active.start) / quantum) * quantum) : now
    const service = this.policy === "cap" ? this.bytesPerSecond / 3 : this.bytesPerSecond
    this.nextLive = Math.max(ready, this.nextLive) + bytes * 1000 / service
    this.later(this.nextLive + this.rtt / 2, receive)
  }

  bytesAtCut(viewed: ReadonlySet<number>, cut = this.now()): { fetched: number; unused: number; requested: number } {
    let fetched = 0, unused = 0, requested = 0
    for (const record of this.scheduled) {
      const sent = Math.round(record.bytes * Math.max(0, Math.min(1, (cut - record.start) / (record.finish - record.start))))
      fetched += sent
      requested += record.bytes
      if (!viewed.has(record.index)) unused += sent
    }
    return { fetched, unused, requested }
  }

  close(): void {
    this.closed = true
    for (const timer of this.timers) clearTimeout(timer)
    this.timers.clear()
  }
}

interface Arrival { readonly id: string; readonly value: string; readonly at: number }
interface Fence { readonly drain: Promise<void>; participants: number }
interface Config {
  readonly mode: Mode
  readonly profile: ProfileName
  readonly policy: BulkPolicy
  readonly bootstrapPages?: number
  readonly boostJump?: boolean
  readonly trace?: (item: Record<string, unknown>) => void
}

export class HistoryShim {
  public readonly link: RateLink
  private readonly stream = new LocalEventStream()
  private readonly pool = new Map<number, HistoricalPage>([[0, pages[0]]])
  private readonly inFlight = new Map<number, Promise<HistoricalPage>>()
  private readonly folds = new Set<AbortSignal>()
  private readonly queued: Msg[] = []
  private ticket = 0
  private fence?: Fence
  private warm = false
  private keepWhole = false
  private advertisedEnd = lastPage
  private renderedTail = "TAIL-FIXTURE "
  private lastStatus = -Infinity
  private edgeWaiting = 0
  private edgeRequestedThrough = 0
  private finalTail = 0
  private nextAdmitted = 1
  private readonly receivedLive = new Map<number, Arrival>()
  public peakCachePages = 1
  public peakClientAnswerRows = 0
  public readonly signals: Array<Record<string, unknown>> = []
  public readonly liveSent: Array<{ readonly index: number; readonly id: string; readonly at: number }> = []

  constructor(private readonly config: Config) {
    this.link = new RateLink(config.profile, config.policy)
    if (config.mode === "horizon") this.advertisedEnd = 2
    for (let index = 1; index <= (config.bootstrapPages ?? (config.mode === "horizon" ? 2 : 0)); index++) this.pool.set(index, pages[index])
    this.peakCachePages = this.pool.size
  }

  private log(kind: string, values: Record<string, unknown> = {}): void {
    const record = { kind, at: this.link.now(), ...values }
    this.signals.push(record)
    this.config.trace?.(record)
  }

  ready(): Promise<void> { return this.stream.ready() }
  now(): number { return this.link.now() }
  progress(): number { return this.finalTail }
  get capacity(): number { return this.pool.size }
  get stockHorizon(): number { return this.advertisedEnd }

  offerLive(): void {
    const index = this.liveSent.length + 1
    const value = `LX${String(index).padStart(4, "0")} `
    const frame = event("session.text.delta", { sessionID, assistantMessageID: tailID, ordinal: 0, delta: value })
    const at = this.now()
    this.liveSent.push({ index, id: frame.id, at })
    this.link.live(240, () => {
      this.receivedLive.set(index, { at, id: frame.id, value })
      while (this.receivedLive.has(this.nextAdmitted)) {
        const received = this.receivedLive.get(this.nextAdmitted)
        assert(received)
        this.receivedLive.delete(this.nextAdmitted++)
        this.finalTail++
        this.publish({ ...frame, id: received.id, data: { ...frame.data, delta: received.value } })
      }
    })
  }

  private publish(frame: Msg): void {
    if (this.fence || this.folds.size) { this.queued.push(frame); return }
    this.handoff([frame])
  }

  private handoff(frames: readonly Msg[]): void {
    for (const frame of frames) if (frame.type === "session.text.delta") this.renderedTail += frame.data.delta
    if (frames.length) this.ticket = this.stream.offer(frames)
  }

  private release(): void {
    if (!this.fence || this.fence.participants || this.folds.size) return
    this.fence = undefined
    const released = this.queued.splice(0)
    this.log("local-release", { queued: released.length })
    this.handoff(released)
  }

  private localFence(signal: AbortSignal | undefined, all: boolean): { readonly drain: Promise<void>; retire(next?: string): void } {
    if (!this.fence) {
      this.fence = { drain: this.stream.drain(this.ticket, 10), participants: 0 }
      this.log("local-enter")
    }
    const current = this.fence
    current.participants++
    if (all && signal && !this.folds.has(signal)) {
      this.folds.add(signal)
      signal.addEventListener("abort", () => { this.folds.delete(signal); this.release() }, { once: true })
    }
    return { drain: current.drain, retire: (next): void => {
      current.participants--
      if (all && signal && !next) this.folds.delete(signal)
      this.release()
    } }
  }

  private load(index: number): Promise<HistoricalPage> {
    const already = this.pool.get(index)
    if (already) return Promise.resolve(already)
    const pending = this.inFlight.get(index)
    if (pending) return pending
    const page = pages[index]
    assert(page)
    const job = new Promise<HistoricalPage>((resolve) => this.link.fetch(page, (wire) => {
      this.pool.set(index, page)
      this.inFlight.delete(index)
      this.peakCachePages = Math.max(this.peakCachePages, this.pool.size)
      this.log("far-arrived", { index, bytes: wire.bytes })
      if (this.edgeWaiting > 0 && index >= this.edgeWaiting && this.edgeRequestedThrough <= index) {
        this.publish(event("rpc.fixture.history.ready", { index, message: "History is ready. Try the key again." }))
        this.edgeWaiting = 0
      }
      resolve(page)
    }))
    this.inFlight.set(index, job)
    return job
  }

  private fill(from: number, through: number): Promise<HistoricalPage[]> {
    return Promise.all(Array.from({ length: Math.max(0, Math.min(through, lastPage) - from + 1) }, (_, offset) => this.load(from + offset)))
  }

  private direction(index: number): void {
    const count = this.config.mode === "ahead1" ? 1 : this.config.mode === "ahead3" ? 3 : this.config.mode === "ahead10" ? 10 : 0
    if (count > 0) void this.fill(index + 1, index + count)
  }

  private async warmNewest(): Promise<void> {
    if (this.warm) return
    if (this.config.mode === "resident") {
      this.keepWhole = true
      this.log("opening-full-fill")
      await this.fill(1, lastPage)
      this.log("opening-full-ready")
    }
    if (this.config.mode === "horizon") void this.fill(3, 10)
    this.direction(0)
    this.warm = true
  }

  private evictThrough(delivered: number): void {
    if (this.keepWhole || this.config.mode === "horizon" || this.config.mode === "resident") return
    // The immutable versions already accepted by the TUI can be evicted from the shim. It still retains its own transcript separately.
    for (const index of this.pool.keys()) if (index > 0 && index < delivered - 1) this.pool.delete(index)
  }

  /** Controlled refresh case. Advancing coverage alone does not change the installed OpenCode cursor. */
  advanceAdvertisedHorizon(): void {
    if (this.config.mode !== "horizon") return
    while (this.pool.has(this.advertisedEnd + 1)) this.advertisedEnd++
    this.log("horizon-moved-in-shim", { through: this.advertisedEnd })
  }

  private edge(index: number, all: boolean): Response {
    this.edgeWaiting = index
    this.edgeRequestedThrough = all && this.config.boostJump !== false ? lastPage : index
    if (all && this.config.boostJump !== false) {
      this.keepWhole = true
      void this.fill(index, lastPage)
    } else void this.load(index)
    const message = all ? "First message is still loading. Try Home again when history is ready." : "Older history is still loading. Try Page Up again when history is ready."
    if (this.now() - this.lastStatus >= 500) {
      this.lastStatus = this.now()
      this.publish(event("rpc.fixture.history.loading", { index, message }))
    }
    this.log("edge-refused", { index, all })
    return Response.json({ _tag: "HistoryStillLoading", message }, { status: 500 })
  }

  private async page(requestURL: URL, signal?: AbortSignal): Promise<Response> {
    const cursor = requestURL.searchParams.get("cursor")
    const index = Number(cursor?.slice(5) ?? 0)
    assert(Number.isInteger(index) && index >= 0 && index <= lastPage)
    const requested = Number(requestURL.searchParams.get("limit") ?? "20")
    const all = cursor !== null && requested === 200
    const id = this.signals.length
    const at = this.now()
    this.log("read", { id, index, all, cached: this.pool.has(index) })
    if (index === 0) await this.warmNewest()
    const last = this.config.mode === "horizon" ? this.advertisedEnd : lastPage
    const through = Math.min(last, index + Math.max(1, Math.floor(requested / pageRows)) - 1)
    const suffixCovered = all && Array.from({ length: last - index + 1 }, (_, offset) => index + offset).every((slot) => this.pool.has(slot))
    if (all && !suffixCovered && this.config.mode !== "horizon") {
      if (this.config.mode === "edge") return this.edge(index, all)
      // Prepare the full advertised suffix before entering the fold. Cached windows alone cannot supply the stock all-pages operation.
      this.keepWhole = true
      this.log("jump-full-fill", { index })
      await this.fill(index, last)
      this.log("jump-full-ready", { index, cancelled: signal?.aborted ?? false })
    }
    if (signal?.aborted) {
      this.log("read-cancel", { id, index, all })
      return Response.json({ _tag: "HistoryReadCancelled", message: "History navigation cancelled" }, { status: 500 })
    }
    if (this.config.mode === "edge" && !this.pool.has(index)) return this.edge(index, all)
    const group = await this.fill(index, through)
    if (index > 0) this.direction(index)
    const fence = this.localFence(signal, all)
    await fence.drain
    const rows = group.toReversed().flatMap((page) => page.rows)
    if (index === 0) rows[rows.length - 1] = assistant(tailID, [text(this.renderedTail)])
    const next = through < last ? `hist/${through + 1}` : undefined
    const payload = JSON.stringify({ data: rows.toReversed(), cursor: { next } })
    this.peakClientAnswerRows = Math.max(this.peakClientAnswerRows, rows.length)
    const response = new Response(null, { headers: { "content-type": "application/json" } })
    Object.defineProperty(response, "text", { value: (): Promise<string> => {
      this.log("reply-text", { id, index, through, all, elapsed: this.now() - at, next: next ?? null })
      setTimeout(() => { fence.retire(next); if (index > 0) this.evictThrough(through) }, 0)
      return Promise.resolve(payload)
    } })
    return response
  }

  async route(input: Parameters<typeof fetch>[0], init?: RequestInit): Promise<Response | undefined> {
    const request = new Request(input, init)
    const url = new URL(request.url)
    if (url.pathname === "/api/event") return this.stream.open(request)
    if (url.pathname === `/api/session/${sessionID}/message` && request.method === "GET") return this.page(url, init?.signal ?? request.signal)
    return undefined
  }

  close(): void { this.link.close() }
}

export function pageForMarker(index: number): number { return Math.floor((lastPage * pageRows + pageRows - 1 - index) / pageRows) }
