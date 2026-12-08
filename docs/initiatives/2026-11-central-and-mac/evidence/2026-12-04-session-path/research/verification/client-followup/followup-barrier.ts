import assert from "node:assert/strict"
import { createGlobalEmitter } from "/Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages/tui/node_modules/@solid-primitives/event-bus/dist/index.js"
import { createEffect, createRoot } from "/Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages/tui/node_modules/solid-js/dist/solid.js"
import { createClientConnection } from "/Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages/client/src/solid/connection.ts"
import { createData, type Data } from "/Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages/client/src/solid/data.ts"
import { OpenCode, type OpenCodeClient, type OpenCodeEvent } from "/Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages/client/src/promise/index.ts"
import { assistant, ev, SESSION, text, user, type Msg } from "../client-probes/code/lib"

export const location = { directory: "/synthetic" }
const viewSession = { id: SESSION, projectID: "prj_fixture", location, title: "Fixture", cost: 0, tokens: { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } }, time: { created: 1, updated: 1 } }
export const baseRows = [user("msg_0010", "fixture question"), assistant("msg_0020", [text("A")])]
export const afterRows = [baseRows[0], assistant("msg_0020", [text("AB")])]
const encoder = new TextEncoder()
const frame = (event: Msg): string => `data: ${JSON.stringify(event)}\n\n`

export function busy(milliseconds: number): void {
  const end = performance.now() + milliseconds
  while (performance.now() < end) { /* Force one occupied JavaScript turn. */ }
}

export async function until(predicate: () => boolean, label: string): Promise<void> {
  const deadline = performance.now() + 5_000
  while (!predicate()) {
    assert(performance.now() < deadline, label)
    await Bun.sleep(1)
  }
}

type EventMap = { [EventType in OpenCodeEvent["type"]]: Extract<OpenCodeEvent, { type: EventType }> }
export interface ClientHarness {
  data: Data
  api: OpenCodeClient
  afterBatch: Set<string>
  readSnapshots: string[]
  dispose(): void
}

export function makeClient(fetch: typeof globalThis.fetch, flushInterval?: number): ClientHarness {
  return createRoot((dispose) => {
    const bus = createGlobalEmitter<EventMap>()
    const api = OpenCode.make({ baseUrl: "http://fixture.invalid", fetch })
    const connection = createClientConnection(api, {
      flushInterval,
      onEvent(event): void { bus.emit(event.type, event) },
    })
    const afterBatch = new Set<string>()
    // Observe via the same public event bus as the plugin, before registering the reducer.
    bus.listen(({ details }): void => {
      queueMicrotask(() => afterBatch.add(details.id))
    })
    const data = createData({ api: () => api, directory: location.directory, connection, event: bus })
    const readSnapshots: string[] = []
    createEffect(() => { readSnapshots.push(JSON.stringify(data.session.message.list(SESSION))) })
    return { data, api, afterBatch, readSnapshots, dispose }
  })
}

interface Resolution { readonly value: Promise<void>; wake(): void }
const signal = (): Resolution => {
  const promise = Promise.withResolvers<void>()
  return { value: promise.promise, wake: (): void => promise.resolve() }
}

interface StreamChunk { readonly frames: string; readonly ticket: number }

export class LocalEventStream {
  private readonly wireQueue: StreamChunk[] = []
  private readonly pullAcks = new Map<number, Resolution>()
  private readonly firstDemand = signal()
  private readonly closed = signal()
  private currentDemand?: ReadableStreamDefaultController<Uint8Array>
  private lastHanded = 0
  private nextTicket = 0
  private stopped = false
  public pulledAfter = 0

  constructor(private readonly highWaterMark: number) {}

  open(request: Request): Response {
    const cleanup = (): void => {
      this.stopped = true
      this.currentDemand = undefined
      this.closed.wake()
    }
    const body = new ReadableStream<Uint8Array>({
      start: (controller): void => {
        this.offer([ev("server.connected", {})])
        request.signal.addEventListener("abort", () => { cleanup(); controller.close() }, { once: true })
      },
      pull: (controller): void => {
        this.currentDemand = controller
        this.firstDemand.wake()
        this.pulledAfter = this.lastHanded
        const ack = this.pullAcks.get(this.lastHanded)
        ack?.wake()
        this.pullAcks.delete(this.lastHanded)
        this.writeOnDemand()
      },
      cancel: cleanup,
    }, { highWaterMark: this.highWaterMark })
    return new Response(body, { headers: { "content-type": "text/event-stream" } })
  }

  private writeOnDemand(): void {
    if (!this.currentDemand || this.stopped) return
    const next = this.wireQueue.shift()
    if (!next) return
    const controller = this.currentDemand
    this.currentDemand = undefined
    this.lastHanded = next.ticket
    controller.enqueue(encoder.encode(next.frames))
  }

  ready(): Promise<void> { return this.firstDemand.value }

  offer(events: readonly Msg[]): number {
    const ticket = ++this.nextTicket
    this.pullAcks.set(ticket, signal())
    this.wireQueue.push({ ticket, frames: events.map(frame).join("") })
    this.writeOnDemand()
    return ticket
  }

  async drain(ticket: number, timerInterval: number): Promise<void> {
    if (ticket === 0) return
    if (this.pulledAfter < ticket) {
      const ack = this.pullAcks.get(ticket)
      assert(ack)
      await Promise.race([ack.value, this.closed.value])
    }
    assert(!this.stopped, "stream closed before its read fence drained")
    // Ordered after the client's timer registration when pull is from a fresh read at HWM zero.
    await new Promise<void>((resolve) => setTimeout(resolve, timerInterval))
    assert(!this.stopped, "stream closed before its read fence drained")
  }
}

export type Resource = "messages" | "permissions" | "forms" | "inbox"
export interface ReadDescriptor {
  readonly resource: Resource
  readonly cursor?: string
  readonly all: boolean
  readonly originalSignal?: AbortSignal
}
export interface CutResponse { readonly value: unknown; readonly continuation?: string }
export type CutProvider = (read: ReadDescriptor, prefix: number) => CutResponse
export type DrainMode = "zero-buffer-timer" | "post-reducer" | "short-timer" | "cohort-only" | "fetch-timer"
export interface FenceOptions { readonly mode?: DrainMode; readonly flushInterval?: number; readonly bodyGate?: (request: ReadDescriptor) => Promise<void>; readonly busyBeforeText?: number }

export class PublicationFence {
  private readonly stream = new LocalEventStream(0)
  private backlog: Array<{ events: readonly Msg[]; facts: number }> = []
  private prefix = 0
  private ticket = 0
  private eventID?: string
  private activeReads = 0
  private pipeline?: { readonly prefix: number; readonly drained: Promise<void> }
  private readonly unmerged = new Map<AbortSignal | undefined, string>()
  public readonly trace: Array<Record<string, unknown>> = []
  public acknowledge?: (eventID: string) => Promise<void>

  constructor(private readonly project: CutProvider, private readonly options: FenceOptions = {}) {}

  ready(): Promise<void> { return this.stream.ready() }

  offer(events: readonly Msg[], facts = 1): void {
    if (this.activeReads || this.unmerged.size) this.backlog.push({ events, facts })
    else this.send(events, facts)
  }

  private send(events: readonly Msg[], facts: number): void {
    this.prefix += facts
    this.eventID = events.at(-1)?.id ?? this.eventID
    this.ticket = this.stream.offer(events)
    this.trace.push({ kind: "handed-to-stream", prefix: this.prefix, count: events.length })
  }

  private endRead(read: ReadDescriptor, remaining?: string): void {
    if (remaining && read.all && !read.originalSignal?.aborted && this.options.mode !== "cohort-only") {
      if (!this.unmerged.has(read.originalSignal)) {
        read.originalSignal?.addEventListener("abort", () => {
          if (this.unmerged.delete(read.originalSignal)) this.releaseIfIdle()
        }, { once: true })
      }
      this.unmerged.set(read.originalSignal, remaining)
      this.trace.push({ kind: "continuation-reserved", cursor: remaining })
    } else if (read.all && this.unmerged.get(read.originalSignal) === read.cursor) {
      this.unmerged.delete(read.originalSignal)
    }
    this.activeReads--
    this.releaseIfIdle()
  }

  private releaseIfIdle(): void {
    if (this.activeReads || this.unmerged.size) return
    this.pipeline = undefined
    this.trace.push({ kind: "release", buffered: this.backlog.length })
    const backlog = this.backlog
    this.backlog = []
    for (const item of backlog) this.send(item.events, item.facts)
  }

  async fetch(input: Parameters<typeof fetch>[0], init?: RequestInit): Promise<Response> {
    const originalSignal = init?.signal ?? undefined
    const request = new Request(input, init)
    const url = new URL(request.url)
    const path = url.pathname
    if (path === "/api/event") return this.stream.open(request)
    if (path === `/api/session/${SESSION}`) return Response.json({ data: viewSession })
    if (path === "/api/session/active") return Response.json({ data: {} })
    if (path === "/api/location") return Response.json(location)
    if (path === "/api/project") return Response.json([])
    if (path === "/api/vcs") return Response.json({ location, data: {} })
    const resource: Resource | undefined = path.endsWith("/message") ? "messages"
      : path.endsWith("/permission") ? "permissions" : path.endsWith("/form") ? "forms"
        : path.endsWith("/inbox") ? "inbox" : undefined
    if (resource === undefined) return Response.json({ _tag: "NotFound", message: "fixture route absent" }, { status: 404 })
    const cursor = url.searchParams.get("cursor") ?? undefined
    const read: ReadDescriptor = { resource, cursor, all: Boolean(cursor && url.searchParams.get("limit") === "200"), originalSignal }
    this.trace.push({ kind: "read", resource, cursor: cursor ?? null, all: read.all })
    this.activeReads++
    if (!this.pipeline) {
      const interval = this.options.flushInterval ?? 10
      const drained = this.options.mode === "post-reducer" && this.eventID && this.acknowledge
        ? this.acknowledge(this.eventID)
        : this.stream.drain(this.ticket, this.options.mode === "short-timer" ? 0 : interval)
      this.pipeline = { prefix: this.prefix, drained }
    }
    const { prefix, drained } = this.pipeline
    await drained
    this.trace.push({ kind: "drained", prefix })
    const page = this.project(read, prefix)
    const serialized = JSON.stringify(page.value)
    const response = new Response(null, { headers: { "content-type": "application/json" } })
    const arm = (): void => { setTimeout(() => this.endRead(read, page.continuation), 0) }
    if (this.options.mode === "fetch-timer") arm()
    Object.defineProperty(response, "text", { value: async (): Promise<string> => {
      await this.options.bodyGate?.(read)
      if (this.options.busyBeforeText) busy(this.options.busyBeforeText)
      this.trace.push({ kind: "body-text", resource, cursor: cursor ?? null, prefix })
      if (this.options.mode !== "fetch-timer") arm()
      return serialized
    } })
    return response
  }
}

export function page(rows: readonly Msg[], cursor?: string): CutResponse {
  return { value: { data: rows.toReversed(), cursor: { next: cursor } }, continuation: cursor }
}

export function listReply(rows: readonly Msg[]): CutResponse { return { value: { data: rows } } }

export function connectFence(fence: PublicationFence, flushInterval?: number): ClientHarness {
  const client = makeClient((input, init) => fence.fetch(input, init), flushInterval)
  fence.acknowledge = (id): Promise<void> => until(() => client.afterBatch.has(id), `missing plugin acknowledgement for ${id}`)
  return client
}
