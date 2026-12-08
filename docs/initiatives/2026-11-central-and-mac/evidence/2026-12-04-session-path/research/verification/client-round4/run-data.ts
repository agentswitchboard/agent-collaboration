import assert from "node:assert/strict"
import { writeFileSync } from "node:fs"
import { createHistoryPrepend } from "/Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages/tui/src/routes/session/history.ts"
import { makeClient, type ClientHarness } from "../followup-barrier"
import { HistoryShim, firstMarker, lastPage, modes, pages, pageForMarker, sessionID, tailID, type BulkPolicy, type Mode, type ProfileName } from "./history-shim"

type Gesture = "slow" | "held" | "fling" | "home"
interface Cell { readonly mode: Mode; readonly profile: ProfileName; readonly policy: BulkPolicy; readonly gesture: Gesture; readonly returns: boolean }
const directory = "/synthetic"
const displayHeight = 40
const height = 4
const round = (n: number): number => Math.round(n * 10) / 10
const samplePercentile = (values: readonly number[], fraction: number): number | null => {
  if (!values.length) return null
  const ordered = values.toSorted((a, b) => a - b)
  return round(ordered[Math.max(0, Math.ceil(ordered.length * fraction) - 1)])
}
const support = (path: string): Response => {
  if (path === "/api/session/active") return Response.json({ data: {} })
  if (path === "/api/location") return Response.json({ directory })
  if (path === "/api/vcs") return Response.json({ location: { directory }, data: {} })
  if (path === "/api/project") return Response.json([])
  if (path.startsWith("/api/session/") && !path.endsWith(sessionID)) return Response.json({ data: [] })
  return Response.json({ data: { id: sessionID, projectID: "prj_fixture", title: "History fixture", location: { directory }, time: { created: 1, updated: 1 }, cost: 0, tokens: { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } } } })
}

function setup(shim: HistoryShim): ClientHarness {
  return makeClient(async (input, init) => await shim.route(input, init) ?? support(new URL(String(input)).pathname))
}

interface EdgeWait { readonly index: number; readonly since: number; knownAt?: number; shownAt?: number; doneAt?: number; refusals: number; requests: number }

class ViewportDriver {
  private rowAt = 0
  private followsTail = true
  private jump?: AbortController
  private readonly prepend
  public readonly viewed = new Set<number>()
  public readonly edge = new Map<number, EdgeWait>()
  public readonly screens: Record<string, unknown>[] = []
  public readonly failures: string[] = []
  public keypresses = 0
  public firstAt?: number

  constructor(private readonly client: ClientHarness, private readonly shim: HistoryShim) {
    this.prepend = createHistoryPrepend({
      sessionID: () => sessionID,
      more: (session) => client.data.session.message.more(session),
      loadMore: async (session): Promise<void> => {
        let begin = 0
        let requestedPage: number | undefined
        try {
          const loading = client.data.session.message.loadMore(session, { beforePublish: () => { begin = this.messages().length } })
          const latest = this.shim.signals.findLast((record) => record.kind === "read")
          if (latest && typeof latest.index === "number" && latest.index > 0) {
            requestedPage = latest.index
            const current = this.edge.get(requestedPage) ?? { index: requestedPage, since: this.shim.now(), refusals: 0, requests: 0 }
            current.requests++
            this.edge.set(requestedPage, current)
          }
          await loading
          if (!this.followsTail) this.rowAt += Math.max(0, this.messages().length - begin) * height
          if (requestedPage) {
            const entry = this.edge.get(requestedPage)
            if (entry) entry.doneAt = this.shim.now()
          }
        } catch (error) {
          this.failures.push(error instanceof Error ? error.message : String(error))
          const entry = requestedPage ? this.edge.get(requestedPage) : undefined
          if (entry) { entry.refusals++; entry.knownAt = this.shim.now() }
          throw error
        }
      },
      afterLayout: (callback): void => { queueMicrotask(callback) },
      active: () => true,
      scrollBy: (amount): void => { if (!this.followsTail) this.rowAt = Math.max(0, this.rowAt + amount); this.draw() },
    })
  }

  messages() { return this.client.data.session.message.list(sessionID) }

  tail(): string {
    const message = this.client.data.session.message.get(sessionID, tailID)
    return message?.type === "assistant" && message.content[0]?.type === "text" ? message.content[0].text : ""
  }

  draw(label?: string): void {
    const messages = this.messages()
    if (this.followsTail) this.rowAt = Math.max(0, messages.length * height - displayHeight)
    const visible = messages.slice(Math.floor(this.rowAt / height), Math.ceil((this.rowAt + displayHeight) / height))
    const at = this.shim.now()
    for (const row of visible) {
      if (row.id === tailID) { this.viewed.add(0); continue }
      if (!row.id.startsWith("msg_hist_")) continue
      const number = Number(row.id.slice("msg_hist_".length))
      const page = pageForMarker(number)
      this.viewed.add(page)
      const wait = this.edge.get(page)
      if (wait && wait.shownAt === undefined) wait.shownAt = at
      if (number === 0 && this.firstAt === undefined) this.firstAt = at
    }
    if (label) this.screens.push({ label, at: round(at), visible: visible.map((row) => row.id), tail: this.followsTail, loaded: messages.length, tailFragments: (this.tail().match(/LX[0-9]+/g) ?? []).length, more: this.client.data.session.message.more(sessionID) })
  }

  up(wheel: boolean): void {
    this.keypresses++
    const delta = wheel ? -12 : -displayHeight / 2
    this.followsTail = false
    if (!wheel) this.prepend.cancel()
    if (this.rowAt <= displayHeight && this.prepend(wheel ? 0 : delta)) return
    this.rowAt = Math.max(0, this.rowAt + delta)
    this.draw()
  }

  bottom(label: string): void {
    this.jump?.abort()
    this.prepend.cancel()
    this.followsTail = true
    this.draw(label)
  }

  async first(): Promise<string> {
    this.jump = new AbortController()
    const local = this.jump.signal
    const found = await this.client.data.session.message.loadMore(sessionID, { all: true, signal: local }).then(() => "done", (error: unknown) => error instanceof Error ? error.message : String(error))
    if (!local.aborted && found === "done") {
      this.followsTail = false
      this.rowAt = 0
      this.draw("jump-published")
    }
    return local.aborted ? "cancelled" : found
  }
}

async function waitFor(check: () => boolean, timeout: number): Promise<boolean> {
  const deadline = performance.now() + timeout
  while (!check() && performance.now() < deadline) await Bun.sleep(10)
  return check()
}

export async function run(cell: Cell): Promise<Record<string, unknown>> {
  const shim = new HistoryShim(cell)
  const client = setup(shim)
  const view = new ViewportDriver(client, shim)
  const observed = new Map<string, number>()
  const handle = client.data.listen(({ details }): void => { if (details.type === "session.text.delta") queueMicrotask(() => observed.set(details.id, shim.now())) })
  let timer: ReturnType<typeof setInterval> | undefined
  try {
    await shim.ready()
    await client.data.session.sync(sessionID)
    await client.data.session.message.sync(sessionID)
    const opened = shim.now()
    view.bottom("opened")
    timer = setInterval(() => { shim.offerLive(); view.draw() }, 40)
    await Bun.sleep(750)
    const started = shim.now()
    let returnAt: number | undefined
    let jumpDone: number | undefined
    let jumpOutcome: string | undefined
    let firstOutcome: string | undefined
    let edgeReadyAt: number | undefined
    if (cell.gesture === "home") {
      const first = view.first()
      if (cell.returns) {
        await Bun.sleep(450)
        returnAt = shim.now()
        view.bottom("end-during-home")
        await Bun.sleep(450)
        // A prefill already admitted before End can stay in flight. The local answer is cancelled later by its original signal.
        if (cell.mode === "edge" || cell.mode === "horizon" || cell.mode === "resident") firstOutcome = await first
      } else {
        firstOutcome = await first
        jumpDone = shim.now()
        jumpOutcome = firstOutcome
        if (cell.mode === "edge" && firstOutcome !== "done") {
          const ready = await waitFor(() => shim.signals.some((record) => record.kind === "far-arrived" && record.index === lastPage), 35_000)
          assert(ready, "edge jump did not finish explicit background fill")
          edgeReadyAt = shim.now()
          jumpOutcome = await view.first()
          jumpDone = shim.now()
        }
      }
    } else {
      const count = cell.gesture === "slow" ? 26 : cell.gesture === "held" ? 78 : 80
      const step = cell.gesture === "slow" ? 230 : cell.gesture === "held" ? 42 : 17
      for (let n = 0; n < count; n++) {
        const continued = n * step
        await Bun.sleep(Math.max(0, started + continued - shim.now()))
        if (cell.returns && n === Math.floor(count / 2)) {
          returnAt = shim.now()
          view.bottom("end-during-scroll")
        }
        if (!cell.returns || returnAt === undefined) view.up(cell.gesture === "fling")
      }
      await Bun.sleep(300)
    }
    view.draw("journey-cutoff")
    const cutoff = shim.now()
    const bytes = shim.link.bytesAtCut(view.viewed, cutoff)
    const loaded = view.messages().length
    const distinct = new Set(view.messages().map((row) => row.id)).size === loaded
    const exactTail = view.tail()
    const indices = [...exactTail.matchAll(/LX([0-9]+)/g)].map((match) => Number(match[1] ?? 0))
    const tailPrefixExact = indices.every((value, index) => value === index + 1)
    const live = shim.liveSent.filter((item) => item.at <= cutoff && observed.has(item.id)).map((item) => (observed.get(item.id) ?? 0) - item.at)
    const visibleAfterReturn = returnAt === undefined ? null : observed.size > 0 && [...observed.values()].some((time) => time > (returnAt ?? 0))
    const withheldOnReturn = returnAt === undefined ? null : Math.min(...[...observed.values()].filter((time) => time > (returnAt ?? 0))) - returnAt
    const pageWaits = [...view.edge.values()].map((item) => ({ ...item, wait: item.shownAt === undefined ? null : round(item.shownAt - item.since), publication: item.doneAt === undefined ? null : round(item.doneAt - item.since) }))
    const readWait = shim.signals.filter((item) => item.kind === "reply-text" && item.index !== 0 && typeof item.elapsed === "number").map((item) => Number(item.elapsed))
    const freeze = shim.signals.filter((item) => item.kind === "local-enter").flatMap((enter) => {
      const end = shim.signals.find((record) => record.kind === "local-release" && Number(record.at) >= Number(enter.at))
      return end ? [Number(end.at) - Number(enter.at)] : []
    })
    const result = { ...cell, opened: round(opened), started: round(started), cutoff: round(cutoff), returnAt: returnAt === undefined ? null : round(returnAt), firstOutcome, jumpOutcome, jumpTime: jumpDone === undefined ? null : round(jumpDone - started), firstTime: view.firstAt === undefined ? null : round(view.firstAt - started), edgeReady: edgeReadyAt === undefined ? null : round(edgeReadyAt - started), distinct, tailPrefixExact, liveP50: samplePercentile(live, 0.5), liveP99: samplePercentile(live, 0.99), liveTotal: live.length, liveAfterReturn: visibleAfterReturn, returnNextLive: withheldOnReturn === null || !Number.isFinite(withheldOnReturn) ? null : round(withheldOnReturn), starts: shim.signals.filter((item) => item.kind === "read" && item.index !== 0).length, readWaitP50: samplePercentile(readWait, 0.5), readWaitWorst: samplePercentile(readWait, 1), edgeWaits: pageWaits, viewed: [...view.viewed].sort((a, b) => a - b), loaded, bytes, peakCachePages: shim.peakCachePages, localFenceWorst: samplePercentile(freeze, 1), failures: view.failures, keys: view.keypresses, screens: view.screens }
    assert(distinct && tailPrefixExact, JSON.stringify({ cell, indices: indices.slice(-8), distinct }))
    if (cell.gesture === "home" && !cell.returns && cell.mode !== "horizon") assert(result.firstTime !== null && view.messages()[0]?.id === "msg_hist_0000")
    if (cell.gesture === "home" && !cell.returns && cell.mode === "horizon") assert(result.firstTime === null && view.messages().length === 60)
    if (returnAt !== undefined && cell.gesture === "home") assert(view.firstAt === undefined || view.firstAt <= returnAt, "late jump landed after End in fixture")
    return result
  } finally {
    if (timer) clearInterval(timer)
    handle()
    client.dispose()
    shim.close()
  }
}

async function horizonCounterfactual(): Promise<Record<string, unknown>> {
  const shim = new HistoryShim({ mode: "horizon", profile: "fast", policy: "cap" })
  const client = setup(shim)
  try {
    await shim.ready()
    await client.data.session.sync(sessionID)
    await client.data.session.message.sync(sessionID)
    await client.data.session.message.loadMore(sessionID)
    await client.data.session.message.loadMore(sessionID)
    const before = { loaded: client.data.session.message.list(sessionID).length, more: client.data.session.message.more(sessionID) }
    assert(await waitFor(() => shim.capacity === 11, 4000))
    shim.advanceAdvertisedHorizon()
    const requestCount = shim.signals.filter((item) => item.kind === "read").length
    await client.data.session.message.loadMore(sessionID)
    const implicitRequests = shim.signals.filter((item) => item.kind === "read").length - requestCount
    client.data.session.message.invalidate(sessionID)
    await client.data.session.message.sync(sessionID)
    const after = { loaded: client.data.session.message.list(sessionID).length, more: client.data.session.message.more(sessionID) }
    assert.deepEqual(before, { loaded: 60, more: false })
    assert.equal(implicitRequests, 0)
    assert.deepEqual(after, { loaded: 20, more: true })
    return { before, implicitRequests, advertised: shim.stockHorizon, after }
  } finally { client.dispose(); shim.close() }
}

const output = process.argv[2]
assert(output)
const slice = process.argv[3] ?? "scroll"
const profile = process.argv[4] as ProfileName
const policy = process.argv[5] as BulkPolicy
assert(profile === "phone" || profile === "fast")
assert(policy === "full" || policy === "cap")
const datasets: Cell[] = slice === "scroll"
  ? modes.flatMap((mode) => (["slow", "held", "fling"] as const).flatMap((gesture) => [false, true].map((returns) => ({ mode, profile, policy, gesture, returns }))))
  : (["ahead1", "ahead3", "ahead10", "resident", "edge", "horizon"] as const).flatMap((mode) => [false, true].map((returns) => ({ mode, profile, policy, gesture: "home", returns })))
const results: Record<string, unknown>[] = []
const failures: string[] = []
// One replica of each wire pacing choice per process. Bound local contention in waves of seven by policy or mode order.
for (let offset = 0; offset < datasets.length; offset += 7) {
  const wave = await Promise.allSettled(datasets.slice(offset, offset + 7).map(run))
  for (const result of wave) if (result.status === "fulfilled") results.push(result.value); else failures.push(String(result.reason?.stack ?? result.reason))
}
const horizon = slice === "scroll" && profile === "fast" && policy === "cap" ? await horizonCounterfactual() : undefined
const fixture = { totalBytes: pages.reduce((sum, page) => sum + page.bytes, 0), pageBytes: pages.map((page) => page.bytes), firstMarker }
writeFileSync(output, JSON.stringify({ slice, profile, policy, fixture, results, failures, horizon }, null, 2))
for (const failure of failures) console.error(failure)
assert.equal(results.length, datasets.length)
