import assert from "node:assert/strict"
import { assistant, event, LocalEventStream, text, user, type Msg } from "./wire-fixture"

export type Arrangement = "inside" | "prefetch" | "hole"
export type Delay = number | "never"
export const A = "ses_probeA0001"
export const location = { directory: "/synthetic" }
export const B = "ses_probeB0001"
export const LIVE_A = "msg_a_0062"
export const LIVE_B = "msg_b_0062"
export const PERMISSION = "per_fixture"
export const historyCursor = "history/0"
export const older = [user("msg_a_0001", "HISTORY-FIRST"), user("msg_a_0002", "HISTORY-SECOND"), user("msg_a_0003", "HISTORY-THIRD")]
export const visibleA = [user("msg_a_0061", "ANCHOR-A"), assistant(LIVE_A, [text("TAIL-A ")])]
export const visibleB = [user("msg_b_0061", "ANCHOR-B"), assistant(LIVE_B, [text("TAIL-B ")])]
export const permission = { id: PERMISSION, sessionID: A, permission: "bash", action: "bash", patterns: ["fixture"], metadata: {}, always: [], time: { created: 1 } }
export const model = { id: "fixture", providerID: "fixture" }

interface SessionView {
  rows: Msg[]
  historyEpoch: number
  permissions: Msg[]
  inbox: Msg[]
}
export type Projection = Map<string, SessionView>
export type ProjectFact = (view: Projection) => void
export interface Fact { readonly event: Msg; readonly project: ProjectFact; readonly label?: string }
interface Config {
  readonly arrangement: Arrangement
  readonly delay: Delay
  readonly trace?: (record: Record<string, unknown>) => void
  readonly startRows?: ReadonlyMap<string, readonly Msg[]>
  readonly cachedRows?: number
  readonly deadline?: number
  readonly forceNewest?: boolean
  readonly safeAll?: boolean
  readonly holeStyle?: "named" | "terminal"
  readonly cursorIdentity?: "anchor"
  readonly errorName?: "InvalidCursorError" | "BadRequest" | "SessionNotFoundError" | "HistoryReadTimeout"
  readonly sourceRows?: readonly Msg[]
  readonly initiallyPendingPermission?: boolean
  readonly interruptEffect?: boolean
  readonly deliverLateFarResponse?: boolean
}

type FailureReason = "read-deadline" | "link-replaced" | "cancelled" | "history-replaced" | "cursor-unavailable"
type FarResult = { readonly kind: "page"; readonly generation: number; readonly historyEpoch: number; readonly rows: Msg[] }
  | { readonly kind: "unavailable"; readonly reason: FailureReason }
interface PageRequest { readonly session: string; readonly cursor?: string; readonly offset: number; readonly before?: string; readonly all: boolean; readonly signal?: AbortSignal }

export function sessionEvent(type: string, sessionID: string, data: Msg): Msg {
  return event(type, { ...data, sessionID })
}

export function appendText(session: string, message: string, fragment: string, label = fragment): Fact {
  return { event: sessionEvent("session.text.delta", session, { assistantMessageID: message, ordinal: 0, delta: fragment }), label,
    project(projection): void {
      const row = projection.get(session)?.rows.find((item) => item.id === message)
      const part = row?.content.findLast((candidate: Msg) => candidate.type === "text")
      if (part) part.text += fragment
    },
  }
}

export function revertFact(session: string, boundary: string): Fact {
  return { event: sessionEvent("session.revert.committed", session, { to: boundary }), label: "revert", project(projection): void {
    const view = projection.get(session)
    assert(view)
    view.historyEpoch++
    view.rows = view.rows.filter((item) => item.id < boundary)
    view.inbox = view.inbox.filter((item) => item.id < boundary)
  } }
}

export class SlowPageShim {
  private readonly stream = new LocalEventStream(0)
  private readonly authoritative: Projection
  private readonly handed: Projection
  private readonly readTimers = new Set<ReturnType<typeof setTimeout>>()
  private readonly onLinkReplaced = new Set<() => void>()
  private readonly pending: Fact[] = []
  private readonly authorityIDs = new Set<string>()
  private readonly cache = new Map<string, { readonly historyEpoch: number; readonly rows: Msg[]; readonly complete: boolean }>()
  private readonly sourceRows: Msg[]
  private ticket = 0
  private fence?: { readonly sequence: number; readonly drain: Promise<void>; readers: number }
  private readonly folds = new Set<AbortSignal>()
  private nextFence = 0
  private generation = 1
  private fill?: Promise<FarResult>
  private closed = false
  private linkOffline = false
  private readonly offlineFacts: Fact[] = []
  public readonly records: Record<string, unknown>[] = []
  public readonly origin = performance.now()

  constructor(private readonly config: Config) {
    const initial = config.startRows ?? new Map([[A, visibleA], [B, visibleB]])
    this.authoritative = new Map([...initial].map(([id, rows]) => [id, {
      rows: structuredClone([...rows]), historyEpoch: 1, inbox: [],
      permissions: id === A && config.initiallyPendingPermission !== false ? [structuredClone(permission)] : [],
    }]))
    this.handed = structuredClone(this.authoritative)
    this.sourceRows = structuredClone([...(config.sourceRows ?? older)])
    if (config.cachedRows) this.cache.set(A, { historyEpoch: 1, rows: this.sourceRows.slice(-config.cachedRows), complete: config.cachedRows >= this.sourceRows.length })
  }

  private record(kind: string, rest: Record<string, unknown> = {}): void {
    const record = { kind, at: performance.now() - this.origin, ...rest }
    this.records.push(record)
    this.config.trace?.(record)
  }

  ready(): Promise<void> { return this.stream.ready() }
  holdingEvents(): boolean { return Boolean(this.fence || this.folds.size) }

  ingest(fact: Fact): void {
    if (this.linkOffline) {
      this.offlineFacts.push(fact)
      this.record("far-offline-fact", { id: fact.event.id, label: fact.label })
      return
    }
    if (this.authorityIDs.has(fact.event.id)) { this.record("duplicate-dropped", { id: fact.event.id }); return }
    this.authorityIDs.add(fact.event.id)
    fact.project(this.authoritative)
    this.record("ingress", { id: fact.event.id, label: fact.label, session: fact.event.data.sessionID })
    if (this.fence || this.folds.size) {
      this.pending.push(fact)
      this.record("queued", { id: fact.event.id, label: fact.label, depth: this.pending.length, session: fact.event.data.sessionID })
    } else this.handoff([fact])
  }

  loseFarLink(): void {
    this.generation++
    this.linkOffline = true
    this.record("far-link-down", { generation: this.generation })
    for (const cancel of [...this.onLinkReplaced]) cancel()
  }

  restoreFarLink(): void {
    this.linkOffline = false
    this.record("far-link-up", { generation: this.generation, replay: this.offlineFacts.length })
    const missed = this.offlineFacts.splice(0)
    missed.forEach((fact) => this.ingest(fact))
  }

  private handoff(facts: readonly Fact[]): void {
    for (const fact of facts) {
      fact.project(this.handed)
      this.record("handoff", { id: fact.event.id, label: fact.label, session: fact.event.data.sessionID })
    }
    if (facts.length) this.ticket = this.stream.offer(facts.map((fact) => fact.event))
  }

  private enter(request: PageRequest): { readonly drain: Promise<void>; retire(): void } {
    if (!this.fence) {
      const sequence = ++this.nextFence
      this.record("fence-enter", { sequence, session: request.session, cursor: request.cursor ?? null })
      this.fence = { sequence, drain: this.stream.drain(this.ticket, 10), readers: 0 }
    }
    const fence = this.fence
    fence.readers++
    let retired = false
    return { drain: fence.drain, retire: (): void => {
      if (retired) return
      retired = true
      fence.readers--
      this.release()
    } }
  }

  private release(): void {
    if (!this.fence || this.fence.readers || this.folds.size) return
    const fence = this.fence
    this.fence = undefined
    const queued = this.pending.splice(0)
    this.record("fence-release", { sequence: fence.sequence, queued: queued.length })
    this.handoff(queued)
  }

  private farPage(request: PageRequest): Promise<FarResult> {
    const generation = this.generation
    const epoch = this.authoritative.get(request.session)?.historyEpoch ?? 1
    const historical = this.sourceRows.filter((row) => {
      const boundary = this.records.findLast((record) => record.kind === "revert-boundary" && record.session === request.session)?.boundary
      return typeof boundary !== "string" || row.id < boundary
    })
    this.record("far-start", { generation, epoch, session: request.session })
    if (this.linkOffline) return Promise.resolve({ kind: "unavailable", reason: "link-replaced" })
    return new Promise<FarResult>((resolve) => {
      let done = false
      let deliveryTimer: ReturnType<typeof setTimeout> | undefined
      const timers: ReturnType<typeof setTimeout>[] = []
      const finish = (result: FarResult): void => {
        if (done) {
          if (result.kind === "page") this.record("late-page-discarded", { generation, epoch, session: request.session })
          return
        }
        done = true
        for (const timer of timers) {
          if (result.kind === "unavailable" && this.config.deliverLateFarResponse && timer === deliveryTimer) continue
          clearTimeout(timer)
          this.readTimers.delete(timer)
        }
        this.onLinkReplaced.delete(onLink)
        request.signal?.removeEventListener("abort", onAbort)
        this.record("far-end", { outcome: result.kind === "page" ? "page" : result.reason, generation, epoch })
        resolve(result)
      }
      const onLink = (): void => finish({ kind: "unavailable", reason: "link-replaced" })
      const onAbort = (): void => finish({ kind: "unavailable", reason: "cancelled" })
      const arm = (callback: () => void, delay: number): ReturnType<typeof setTimeout> => {
        const timer = setTimeout(() => { this.readTimers.delete(timer); callback() }, delay)
        timers.push(timer)
        this.readTimers.add(timer)
        return timer
      }
      this.onLinkReplaced.add(onLink)
      if (request.signal?.aborted || this.closed) { onAbort(); return }
      request.signal?.addEventListener("abort", onAbort, { once: true })
      if (typeof this.config.delay === "number") deliveryTimer = arm(() => finish({ kind: "page", generation, historyEpoch: epoch, rows: structuredClone(historical) }), this.config.delay)
      if (this.config.deadline !== undefined) arm(() => finish({ kind: "unavailable", reason: "read-deadline" }), this.config.deadline)
    })
  }

  private accept(result: FarResult, request: PageRequest, cutEpoch?: number): FailureReason | undefined {
    if (result.kind === "unavailable") return result.reason
    if (result.generation !== this.generation) return "link-replaced"
    if (result.historyEpoch !== (cutEpoch ?? this.authoritative.get(request.session)?.historyEpoch)) return "history-replaced"
    this.cache.set(request.session, { historyEpoch: result.historyEpoch, rows: result.rows, complete: true })
    this.record("coverage-installed", { session: request.session, epoch: result.historyEpoch, count: result.rows.length })
    return undefined
  }

  private background(request: PageRequest): void {
    if (this.fill) return
    // A cache fill belongs to the device, not to the lifetime of the stock read.
    const fill = this.farPage({ ...request, signal: undefined })
    this.fill = fill
    void fill.then((result) => { this.accept(result, request); if (this.fill === fill) this.fill = undefined })
  }

  private reply(value: unknown, status: number, retire?: () => void): Response {
    if (!retire) return Response.json(value, { status })
    const response = new Response(null, { status, headers: { "content-type": "application/json" } })
    const serialized = JSON.stringify(value)
    Object.defineProperty(response, "text", { value: (): Promise<string> => {
      // The pinned request-to-store chain is Promise-only from here. Retire after its checkpoint.
      setTimeout(retire, 0)
      return Promise.resolve(serialized)
    } })
    return response
  }

  private failure(request: PageRequest, reason: FailureReason, retire?: () => void): Response {
    this.record("read-failure", { reason, session: request.session, cursor: request.cursor ?? null })
    const name = this.config.errorName ?? "InvalidCursorError"
    const status = name === "SessionNotFoundError" ? 404 : name === "HistoryReadTimeout" ? 500 : 400
    return this.reply({ _tag: name, sessionID: request.session, message: `Fixture history temporarily unavailable (${reason})` }, status, retire)
  }

  private async readPage(request: PageRequest): Promise<Response> {
    const current = this.authoritative.get(request.session)
    assert(current)
    this.record("page-entry", { session: request.session, cursor: request.cursor ?? null, all: request.all })
    const cold = request.cursor !== undefined && request.session === A && this.cache.get(A)?.historyEpoch !== current.historyEpoch
    const partial = request.cursor !== undefined && request.session === A && this.cache.get(A)?.complete === false
    const needsFar = Boolean(cold || partial && this.config.arrangement !== "hole" || !request.cursor && this.config.forceNewest)
    if (needsFar && this.config.arrangement === "prefetch") {
      const result = await this.farPage(request)
      const failure = this.accept(result, request)
      if (failure) return this.failure(request, failure)
    }
    if (this.config.arrangement === "hole" && (cold || partial)) {
      this.background(request)
      if (request.all && this.config.safeAll) return this.failure(request, "cursor-unavailable")
    }
    const fence = this.enter(request)
    try { await fence.drain } catch (error) { fence.retire(); throw error }
    const prefix = this.handed.get(request.session)
    assert(prefix)
    if (needsFar && this.config.arrangement === "inside") {
      const result = await this.farPage(request)
      const failure = this.accept(result, request, prefix.historyEpoch)
      if (failure) return this.failure(request, failure, fence.retire)
    }
    if (request.signal?.aborted) return this.failure(request, "cancelled", fence.retire)
    const retained = this.cache.get(request.session)
    const covered = retained?.historyEpoch === prefix.historyEpoch ? retained : undefined
    const history = (covered?.rows ?? []).filter((row) => request.before === undefined || row.id < request.before)
    const full = Boolean(covered?.complete)
    if (!request.cursor) return this.reply({ data: prefix.rows.toReversed(), cursor: { next: request.session === A ? historyCursor : undefined } }, 200, fence.retire)
    const end = Math.max(0, history.length - request.offset)
    const rows = history.slice(Math.max(0, end - 1), end)
    const nextOffset = request.offset + rows.length
    const next = (end > 1 || !full) && this.config.holeStyle !== "terminal"
      ? this.config.cursorIdentity === "anchor" ? (rows.length ? `history/anchor/${rows[0].id}` : request.cursor) : `history/${nextOffset}`
      : undefined
    const key = request.signal
    if (request.all && key && next && (full || this.config.arrangement !== "hole") && !this.folds.has(key)) {
      this.folds.add(key)
      key.addEventListener("abort", () => { this.folds.delete(key); this.release() }, { once: true })
    }
    const retire = (): void => {
      if (request.all && request.signal && !next) this.folds.delete(request.signal)
      fence.retire()
    }
    this.record("page-reply", { session: request.session, offset: request.offset, count: rows.length, next: next ?? null, hole: !full, cutEpoch: prefix.historyEpoch })
    return this.reply({ data: rows.toReversed(), cursor: { next }, ...(full ? {} : { coverage: { kind: "history-pending", resume: next ?? request.cursor } }) }, 200, retire)
  }

  async route(input: Parameters<typeof fetch>[0], init?: RequestInit): Promise<Response | undefined> {
    const signal = init?.signal ?? undefined
    const request = new Request(input, init)
    const url = new URL(request.url)
    if (url.pathname === "/api/event") return this.stream.open(request)
    const route = /^\/api\/session\/([^/]+)(\/.*)?$/.exec(url.pathname)
    if (!route) return undefined
    const session = route[1]
    const path = route[2] ?? ""
    const state = this.handed.get(session)
    if (!state) return undefined
    const cursor = url.searchParams.get("cursor") ?? undefined
    const before = cursor?.startsWith("history/anchor/") ? cursor.slice("history/anchor/".length) : undefined
    const descriptor = { session, cursor, before, all: Boolean(cursor && url.searchParams.get("limit") === "200"), offset: before ? 0 : Number(cursor?.split("/").at(-1) ?? "0"), signal }
    if (request.method === "GET" && path === "/message") return this.readPage(descriptor)
    if (request.method === "GET" && path === "/permission") return this.reply({ data: state.permissions }, 200)
    if (request.method === "GET" && path === "/inbox") return this.reply({ data: state.inbox }, 200)
    if (request.method !== "POST") return undefined
    if (path === "/prompt") {
      const body = await request.json()
      const id = body.id
      const item = { id, sessionID: session, type: "user", delivery: "steer", payload: { text: body.text }, time: { created: 100 } }
      this.record("action", { action: "prompt", session, held: Boolean(this.fence), id })
      this.ingest({ event: sessionEvent("session.inbox.enqueued", session, { inboxID: id, item: { type: "user", payload: item.payload, delivery: "steer" } }), label: "prompt-enqueued", project(view): void {
        const target = view.get(session)
        assert(target)
        target.inbox.push(item)
        target.rows.push(user(id, item.payload.text, 100))
      } })
      this.ingest({ event: sessionEvent("session.inbox.delivered", session, { inboxID: id }), label: "prompt-delivered", project(view): void {
        const target = view.get(session)
        assert(target)
        target.inbox = target.inbox.filter((entry) => entry.id !== id)
      } })
      return this.reply({ data: item }, 200)
    }
    if (path === "/interrupt") {
      this.record("action", { action: "interrupt", session, held: Boolean(this.fence) })
      if (this.config.interruptEffect) {
        const stopped = sessionEvent("session.execution.interrupted", session, { reason: "user" })
        this.ingest({ event: stopped, label: "interruption-echo", project(view): void {
          const target = view.get(session)
          assert(target)
          target.rows.push({ id: stopped.id.replace(/^evt_/, "msg_"), type: "idle", outcome: "interrupted", time: { created: stopped.created } })
        } })
      }
      return this.reply({ interrupted: true }, 200)
    }
    if (path === `/permission/${PERMISSION}/reply`) {
      this.record("action", { action: "permission", session, held: Boolean(this.fence) })
      this.ingest({ event: sessionEvent("permission.replied", session, { requestID: PERMISSION, decision: "once" }), label: "permission-replied", project(view): void {
        const target = view.get(session)
        assert(target)
        target.permissions = target.permissions.filter((item) => item.id !== PERMISSION)
      } })
      return new Response(null, { status: 204 })
    }
    return undefined
  }

  revert(boundary: string): void {
    this.record("revert-boundary", { session: A, boundary })
    this.ingest(revertFact(A, boundary))
  }

  close(): void {
    this.closed = true
    for (const cancel of [...this.onLinkReplaced]) cancel()
    for (const timer of this.readTimers) clearTimeout(timer)
    this.readTimers.clear()
  }
}
