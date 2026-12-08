import assert from "node:assert/strict"
import { writeFileSync } from "node:fs"
import { createHistoryPrepend } from "/Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages/tui/src/routes/session/history.ts"
import { makeClient, until, type ClientHarness } from "../followup-barrier"
import { assistant, text, tool, user, type Msg } from "../../client-probes/code/lib"
import { A, B, LIVE_A, LIVE_B, PERMISSION, SlowPageShim, appendText, location, older, sessionEvent, visibleA, type Arrangement, type Delay, type Fact } from "./slow-page-shim"

const arrangements: readonly Arrangement[] = ["inside", "prefetch", "hole"]
const delays: readonly Delay[] = [50, 500, 3000, "never"]
const milliseconds = (value: number): number => Math.round(value * 10) / 10
const rows = (client: ClientHarness, session = A): Msg[] => JSON.parse(JSON.stringify(client.data.session.message.list(session)))
const ids = (messages: Msg[]): string[] => messages.map((message) => message.id)
const tail = (messages: Msg[], message: string): string => messages.find((row) => row.id === message)?.content[0]?.text ?? ""
const fallbackRoute = (url: URL): Response => {
  const route = url.pathname
  if (route === "/api/location") return Response.json(location)
  if (route === "/api/project") return Response.json([])
  if (route === "/api/session/active") return Response.json({ data: {} })
  if (route === "/api/vcs") return Response.json({ location, data: {} })
  if (route.endsWith("/form")) return Response.json({ data: [] })
  const session = route.split("/").at(-1)
  return Response.json({ data: { id: session, projectID: "prj_fixture", location, title: session === A ? "Session A" : "Session B", time: { created: 1, updated: 1 }, cost: 0, tokens: { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } } } })
}

function connect(shim: SlowPageShim): ClientHarness {
  return makeClient(async (input, init) => await shim.route(input, init) ?? fallbackRoute(new URL(String(input))))
}

async function open(shim: SlowPageShim, client: ClientHarness, both = false): Promise<void> {
  await shim.ready()
  for (const session of both ? [A, B] : [A]) {
    await client.data.session.sync(session)
    await client.data.session.message.sync(session)
    await client.data.session.permission.sync(session)
    await client.data.session.pending.sync(session)
  }
  await until(() => !shim.holdingEvents(), "initial reads still fenced")
}

function historyJourney(client: ClientHarness, route: () => string) {
  let viewportAnchor = "msg_a_0061"
  const state = { accepted: 0, applied: 0, afterLayoutEffects: 0, scrollMoves: [] as number[], firstVisible: () => viewportAnchor, failures: [] as string[] }
  const navigate = createHistoryPrepend({
    sessionID: route,
    more: (session) => client.data.session.message.more(session),
    async loadMore(session): Promise<void> {
      try {
        await client.data.session.message.loadMore(session, { beforePublish: () => {
          if (route() !== session) return
          state.applied++
          // Model the clicked anchor id. The native probe supplies screen coordinates and captures.
          if (!ids(rows(client, session)).includes(viewportAnchor)) viewportAnchor = rows(client, session)[0]?.id ?? ""
        } })
      } catch (error) {
        state.failures.push(error instanceof Error ? `${error.name}: ${error.message}` : String(error))
        throw error
      }
    },
    afterLayout(callback): void { state.afterLayoutEffects++; queueMicrotask(callback) },
    active: (session) => route() === session,
    scrollBy(amount): void { state.scrollMoves.push(amount) },
  })
  return { state, invoke(amount = -3): boolean { const accepted = navigate(amount); if (accepted) state.accepted++; return accepted } }
}

interface TrafficReceipt { readonly id: string; readonly session: string; readonly marker: string; readonly started: number; applied?: number }
async function streamAndActions(arrangement: Arrangement, delay: Delay, options: { deadline?: number; unbounded?: boolean; warm?: boolean; reconnect?: boolean; revert?: boolean } = {}): Promise<Record<string, unknown>> {
  const shim = new SlowPageShim({ arrangement, delay, deadline: options.deadline, safeAll: true, deliverLateFarResponse: options.reconnect })
  const client = connect(shim)
  try {
    await open(shim, client, options.warm)
    let route = A
    const view = historyJourney(client, () => route)
    const preexisting = appendText(A, LIVE_A, "PRE ", "before-cut")
    shim.ingest(preexisting)
    const activeAt = performance.now()
    assert(view.invoke())
    const started = new Map<string, TrafficReceipt>()
    const expected: Record<string, string> = { [A]: "TAIL-A PRE ", [B]: "TAIL-B " }
    const samples: Array<Record<string, unknown>> = []
    const stamp = (): number => performance.now() - activeAt
    const sample = (label: string): void => samples.push({ at: milliseconds(stamp()), label, route, a: tail(rows(client), LIVE_A), b: tail(rows(client, B), LIVE_B), pending: client.data.session.pending.list(A).map((item) => item.id), permissions: client.data.session.permission.list(A)?.length, visibleRows: ids(rows(client, route)), loadingA: client.data.session.message.loading(A) })
    const listener = client.data.listen(({ details }): void => {
      const receipt = started.get(details.id)
      if (receipt) queueMicrotask(() => { receipt.applied = stamp() })
    })
    const ticks = typeof delay === "number" ? Math.max(16, Math.ceil((delay + 120) / 20)) : options.unbounded ? 161 : 22
    let tick = 0
    let duplicate: Fact | undefined
    const interval = setInterval(() => {
      tick++
      const marker = `F${String(tick).padStart(3, "0")} `
      const targets = options.warm ? [[A, LIVE_A], [B, LIVE_B]] : [[A, LIVE_A]]
      for (const [session, message] of targets) {
        const fragment = appendText(session, message, marker, `text-${tick}`)
        duplicate ??= fragment
        started.set(fragment.event.id, { id: fragment.event.id, session, marker, started: stamp() })
        expected[session] += marker
        shim.ingest(fragment)
      }
    }, 20)
    const timers: ReturnType<typeof setTimeout>[] = []
    const schedule = (when: number, callback: () => void): void => { timers.push(setTimeout(callback, when)) }
    const actions: Record<string, { readonly sent: number; reply?: number; pendingAtReply?: boolean; permissionsAtReply?: number }> = {}
    function runAction(name: string, send: () => Promise<unknown>): void {
      const item = { sent: stamp() } as { sent: number; reply?: number; pendingAtReply?: boolean; permissionsAtReply?: number }
      actions[name] = item
      void send().then(() => {
        item.reply = stamp()
        item.pendingAtReply = client.data.session.pending.list(A).some((pending) => pending.id === "msg_a_0063")
        item.permissionsAtReply = client.data.session.permission.list(A)?.length
      })
    }
    schedule(27, () => runAction("prompt", () => client.data.session.prompt({ sessionID: A, id: "msg_a_0063", text: "PROMPT-FIXTURE", model: { id: "fixture", providerID: "fixture" } })))
    schedule(29, () => runAction("interrupt", () => client.api.session.interrupt({ sessionID: A, resume: true })))
    schedule(31, () => runAction("permission", () => client.data.session.permission.reply({ sessionID: A, requestID: PERMISSION, decision: "once" })))
    if (options.warm) {
      schedule(72, () => { route = B; sample("warm-B-entry") })
      schedule(170, () => sample("warm-B-while-A-read"))
      schedule(195, () => { route = A; sample("warm-A-return") })
    }
    if (options.reconnect) {
      schedule(74, () => shim.loseFarLink())
      schedule(165, () => { shim.restoreFarLink(); if (duplicate) shim.ingest(duplicate) })
    }
    if (options.revert) schedule(75, () => shim.revert("msg_a_0061"))
    schedule(85, () => sample("during"))
    if (ticks > 30) schedule(550, () => sample("mid-run"))
    if (ticks > 100) schedule(2700, () => sample("late-run"))
    try { await until(() => tick >= ticks, "traffic cadence stopped") } finally { clearInterval(interval); timers.forEach(clearTimeout) }
    const censoredAt = stamp()
    const censored = client.data.session.message.loading(A)
    const queuedAtCensor = shim.records.filter((entry) => entry.kind === "queued").length
    if (censored) sample("still-pending-at-censor")
    if (!censored || !options.unbounded) {
      await until(() => !client.data.session.message.loading(A) && (options.revert || [...started.values()].at(-1)?.applied !== undefined), "scenario did not settle")
    } else if (arrangement !== "inside") {
      await until(() => [...started.values()].at(-1)?.applied !== undefined, "unbounded far read blocked independent live text")
    }
    sample("end")
    const final = samples.at(-1)
    assert(final)
    const missing = [...started.values()].filter((item) => item.applied === undefined).length
    const measure = [...started.values()].filter((item) => item.applied !== undefined).map((item) => (item.applied ?? 0) - item.started)
    const registers = shim.records.filter((record) => record.kind === "fence-enter" && record.cursor !== null)
    const holds = registers.map((enter) => {
      const exit = shim.records.find((record) => record.kind === "fence-release" && record.sequence === enter.sequence)
      return { at: enter.at, ms: exit ? milliseconds(Number(exit.at) - Number(enter.at)) : null, peak: exit?.queued ?? queuedAtCensor }
    })
    const readFailures = view.state.failures.slice()
    const actionEvents = Object.fromEntries(shim.records.filter((record) => record.kind === "action").map((event) => [String(event.action), event.held]))
    const actionHandoff = shim.records.filter((record) => record.kind === "handoff" && ["prompt-delivered", "permission-replied"].includes(String(record.label)))
      .map((record) => ({ label: record.label, delayFromIngress: milliseconds(Number(record.at) - Number(shim.records.find((entry) => entry.kind === "ingress" && entry.id === record.id)?.at ?? record.at)) }))
    const oldRow = ids(rows(client)).some((id) => older.some((history) => history.id === id))
    const expectedOldRow = typeof delay === "number" && arrangement !== "hole" && !options.reconnect && !(options.revert && arrangement === "prefetch")
    const reached = (options.unbounded && arrangement === "inside")
      ? censored && final.a === "TAIL-A PRE " && missing === started.size
      : (options.revert ? final.a === "" && !ids(rows(client)).includes("msg_a_0061") : final.a === expected[A]) && (!options.warm || final.b === expected[B])
    const candidateFenced = !options.reconnect || shim.records.some((record) => record.kind === "late-page-discarded")
    const pass = reached && oldRow === expectedOldRow && candidateFenced && Object.values(actions).length === 3 && Object.values(actions).every((action) => action.reply !== undefined)
    listener()
    return { arrangement, delay, options, pass, ticks, maxTextDelay: measure.length ? milliseconds(Math.max(...measure)) : null, missing, censored, censoredAt: milliseconds(censoredAt), queuedAtCensor, holds, oldRow, expectedOldRow, readFailures, samples, actions, actionEvents, actionHandoff, afterLayoutEffects: view.state.afterLayoutEffects, logicalAnchor: view.state.firstVisible(), far: shim.records.filter((entry) => ["far-start", "far-end", "far-link-down", "far-link-up", "late-page-discarded", "duplicate-dropped", "page-reply", "read-failure", "coverage-installed"].includes(String(entry.kind))), traffic: [...started.values()] }
  } finally { shim.close(); client.dispose() }
}

async function pageShape(kind: "empty-next" | "partial-next" | "empty-terminal" | "all-loop" | "all-bounded" | "prefilled-all" | "named-timeout" | "invalid-cursor" | "session-not-found"): Promise<Record<string, unknown>> {
  const abort = new AbortController()
  const arrangement: Arrangement = kind === "named-timeout" ? "inside" : kind === "invalid-cursor" || kind === "session-not-found" ? "prefetch" : "hole"
  const shim = new SlowPageShim({ arrangement, delay: kind === "empty-next" || kind === "partial-next" || kind === "empty-terminal" ? 110 : "never", deadline: ["named-timeout", "invalid-cursor", "session-not-found"].includes(kind) ? 45 : undefined, cachedRows: kind === "partial-next" ? 1 : kind === "prefilled-all" ? 3 : 0, safeAll: kind !== "all-loop", holeStyle: kind === "empty-terminal" ? "terminal" : "named", errorName: kind === "session-not-found" ? "SessionNotFoundError" : kind === "named-timeout" ? "HistoryReadTimeout" : "InvalidCursorError", trace(record): void {
    if (kind === "all-loop" && record.kind === "page-entry" && record.cursor !== null && shim.records.filter((item) => item.kind === "page-entry" && item.cursor !== null).length === 6) abort.abort()
  } })
  const client = connect(shim)
  try {
    await open(shim, client)
    const view = historyJourney(client, () => A)
    const outcome: string[] = []
    const historyGets = (): unknown[] => shim.records.filter((item) => item.kind === "page-entry" && item.cursor !== null).map((item) => item.cursor)
    let manualRetry: boolean | undefined
    let storedBeforeRetry: string[] | undefined
    let requestsBeforeRetry: number | undefined
    let moreBeforeRetry: boolean | undefined
    if (kind === "all-loop" || kind === "all-bounded" || kind === "prefilled-all") {
      await client.data.session.message.loadMore(A, { all: true, signal: abort.signal }).then(() => outcome.push("resolved"), (error: unknown) => outcome.push(error instanceof Error ? error.name : String(error)))
    } else {
      assert(view.invoke())
      await until(() => !client.data.session.message.loading(A), "first older read unfinished")
      await Bun.sleep(8)
      storedBeforeRetry = ids(rows(client))
      moreBeforeRetry = client.data.session.message.more(A)
      if (["empty-next", "partial-next", "empty-terminal"].includes(kind)) {
        await until(() => shim.records.some((item) => item.kind === "coverage-installed"), "background fill absent")
        requestsBeforeRetry = historyGets().length
        manualRetry = view.invoke()
        await until(() => !client.data.session.message.loading(A), "manual older read unfinished")
      } else if (kind === "named-timeout" || kind === "invalid-cursor" || kind === "session-not-found") {
        manualRetry = view.invoke()
        await until(() => !client.data.session.message.loading(A), "retry unfinished")
      }
    }
    await Bun.sleep(5)
    const result = { kind, requests: historyGets(), rows: ids(rows(client)), storedBeforeRetry, requestsBeforeRetry, moreBeforeRetry, manualRetry, moreAtEnd: client.data.session.message.more(A), missing: client.data.session.missing(A), outcome, viewport: view.state.firstVisible(), scrollMoves: view.state.scrollMoves, afterLayout: view.state.afterLayoutEffects, failures: view.state.failures, coverage: shim.records.filter((item) => item.kind === "page-reply") }
    return result
  } finally { shim.close(); client.dispose() }
}

interface MatrixExample { name: string; start: Msg[]; end: Msg[]; event: Msg; wrong: string[] }
const assistantRow = (content: Msg[]): Msg[] => [visibleA[0], assistant(LIVE_A, content)]
const reason = (value: string): Msg => ({ type: "reasoning", text: value, time: { created: 1 } })
const toolRow = (output: string): Msg => ({ ...tool("tool_fixture", "running"), state: { status: "running", input: { command: "echo fixture" }, metadata: { output } } })
const step = (type: string, fields: Msg): Msg => sessionEvent(type, A, { assistantMessageID: LIVE_A, ...fields })
const matrix: readonly MatrixExample[] = [
  { name: "text", start: assistantRow([text("A")]), end: assistantRow([text("AB")]), event: step("session.text.delta", { ordinal: 0, delta: "B" }), wrong: ["stale-after", "fresh-before"] },
  { name: "reasoning delta", start: assistantRow([reason("A")]), end: assistantRow([reason("AB")]), event: step("session.reasoning.delta", { ordinal: 0, delta: "B" }), wrong: ["stale-after", "fresh-before"] },
  { name: "reasoning start", start: assistantRow([reason("A")]), end: assistantRow([reason("A"), reason("")]), event: step("session.reasoning.started", { ordinal: 1 }), wrong: ["stale-after", "fresh-before"] },
  { name: "tool progress", start: assistantRow([toolRow("A")]), end: assistantRow([toolRow("AB")]), event: step("session.tool.progress", { id: "tool_fixture", metadata: { output: "AB" } }), wrong: ["stale-after"] },
  { name: "remote revert", start: visibleA, end: [visibleA[0]], event: sessionEvent("session.revert.committed", A, { to: LIVE_A }), wrong: ["stale-after"] },
]

async function crossing(arrangement: Arrangement, example: MatrixExample, wrong: string, ingress: string): Promise<Record<string, unknown>> {
  const shim = new SlowPageShim({ arrangement, delay: 14, forceNewest: true, startRows: new Map([[A, example.start]]) })
  const client = connect(shim)
  const projected = structuredClone(example.end)
  if (example.name === "reasoning start") projected[1].content[1].time.created = example.event.created
  const fact: Fact = { event: example.event, project(view): void {
    const session = view.get(A)
    assert(session)
    session.rows = structuredClone(projected)
    if (example.name === "remote revert") session.historyEpoch++
  } }
  try {
    await open(shim, client)
    if (ingress !== "after-fetch-entry") {
      shim.ingest(fact)
      if (ingress === "before-read") await until(() => client.afterBatch.has(fact.event.id), "pre-read event did not publish")
    }
    client.data.session.message.invalidate(A)
    const sync = client.data.session.message.sync(A).then(() => "published", (error: unknown) => error instanceof Error ? error.name : String(error))
    if (ingress === "after-fetch-entry") {
      const waitForKind = arrangement === "inside" ? "far-start" : "page-entry"
      await until(() => shim.records.filter((item) => item.kind === waitForKind).length >= 2, "crossing read did not reach fetch")
      shim.ingest(fact)
    }
    const outcome = await sync
    await until(() => client.afterBatch.has(fact.event.id), "crossing event did not publish")
    const actual = rows(client)
    return { arrangement, example: example.name, weakOrder: wrong, ingress, outcome, pass: JSON.stringify(actual) === JSON.stringify(projected) }
  } finally { shim.close(); client.dispose() }
}

async function cursorAfterRevert(stable: boolean): Promise<Record<string, unknown>> {
  const shim = new SlowPageShim({ arrangement: "prefetch", delay: 14, cachedRows: 3, cursorIdentity: stable ? "anchor" : undefined })
  const client = connect(shim)
  try {
    await open(shim, client)
    await client.data.session.message.loadMore(A)
    assert.deepEqual(ids(rows(client)), ["msg_a_0003", "msg_a_0061", "msg_a_0062"])
    const oldCursor = shim.records.findLast((record) => record.kind === "page-reply")?.next
    shim.revert("msg_a_0003")
    await until(() => rows(client).length === 0, "remote revert did not delete rows")
    await client.data.session.message.loadMore(A)
    const expected = ["msg_a_0002"]
    const actual = ids(rows(client))
    return { stable, oldCursor, expected, actual, pass: JSON.stringify(expected) === JSON.stringify(actual), events: shim.records.filter((record) => ["revert-boundary", "far-start", "coverage-installed", "page-reply"].includes(String(record.kind))) }
  } finally { shim.close(); client.dispose() }
}

async function fullyResident(): Promise<Record<string, unknown>> {
  const shim = new SlowPageShim({ arrangement: "prefetch", delay: "never", cachedRows: 3 })
  const client = connect(shim)
  const abort = new AbortController()
  const two = appendText(A, LIVE_A, "TWO ")
  const one = appendText(A, LIVE_A, "ONE ")
  try {
    await open(shim, client)
    // During this synthetic outage, socket/local SSE stays up. Late far facts arrive only in replay.
    shim.loseFarLink()
    shim.ingest(one)
    const reading = client.data.session.message.loadMore(A, { all: true, signal: abort.signal })
    await reading
    const during = { ids: ids(rows(client)), tail: tail(rows(client), LIVE_A) }
    shim.ingest(two)
    shim.restoreFarLink()
    await until(() => client.afterBatch.has(two.event.id), "resident tail did not replay")
    const final = { ids: ids(rows(client)), tail: tail(rows(client), LIVE_A) }
    const expectedIDs = [...older.map((message) => message.id), ...visibleA.map((message) => message.id)]
    const farReads = shim.records.filter((record) => record.kind === "far-start").length
    return { during, final, farReads, pass: farReads === 0 && JSON.stringify(final.ids) === JSON.stringify(expectedIDs) && during.tail === "TAIL-A " && final.tail === "TAIL-A ONE TWO " }
  } finally { shim.close(); client.dispose() }
}

async function actualInterruptEffect(arrangement: Arrangement): Promise<Record<string, unknown>> {
  const shim = new SlowPageShim({ arrangement, delay: 150, interruptEffect: true })
  const client = connect(shim)
  try {
    await open(shim, client)
    const start = sessionEvent("session.execution.started", A, {})
    shim.ingest({ event: start, project(): void {} })
    await until(() => client.data.session.status(A) === "running", "execution not running at interrupt")
    const reading = client.data.session.message.loadMore(A)
    await until(() => shim.records.some((entry) => entry.kind === "page-entry" && entry.cursor !== null), "older read absent")
    const sent = performance.now()
    const result = await client.api.session.interrupt({ sessionID: A, resume: true })
    const response = milliseconds(performance.now() - sent)
    const atReply = client.data.session.status(A)
    await until(() => client.data.session.status(A) === "idle", "interrupt publication stuck")
    const idle = milliseconds(performance.now() - sent)
    await reading
    const marker = rows(client).find((item) => item.type === "idle" && item.outcome === "interrupted")?.id
    return { arrangement, result, response, idle, atReply, marker, pass: Boolean(result.interrupted && marker) && (arrangement === "inside" ? idle >= 140 : idle < 120) }
  } finally { shim.close(); client.dispose() }
}

async function emptyNewestCounterfactual(): Promise<Record<string, unknown>> {
  const shim = new SlowPageShim({ arrangement: "hole", delay: "never" })
  let returnEmpty = false
  const client = makeClient(async (input, init) => {
    const url = new URL(String(input))
    if (returnEmpty && url.pathname === `/api/session/${A}/message` && !url.searchParams.has("cursor")) {
      return Response.json({ data: [], cursor: { next: "history/0" }, coverage: { kind: "history-pending" } })
    }
    return await shim.route(input, init) ?? fallbackRoute(url)
  })
  try {
    await open(shim, client)
    const before = ids(rows(client))
    returnEmpty = true
    client.data.session.message.invalidate(A)
    await client.data.session.message.sync(A)
    const after = ids(rows(client))
    const more = client.data.session.message.more(A)
    assert(before.length > 0 && after.length === 0 && more)
    return { before, after, more }
  } finally { shim.close(); client.dispose() }
}

const output = process.argv[2]
assert(output)
const measurements = await Promise.all(arrangements.flatMap((arrangement) => delays.map((delay) => streamAndActions(arrangement, delay, delay === "never" ? { deadline: 250 } : {}))))
const specials = await Promise.all([
  streamAndActions("inside", "never", { unbounded: true }),
  streamAndActions("prefetch", "never", { unbounded: true, warm: true }),
  ...arrangements.flatMap((arrangement) => [
    streamAndActions(arrangement, 500, { warm: true }),
    streamAndActions(arrangement, "never", { warm: true, deadline: 250 }),
    streamAndActions(arrangement, 500, { reconnect: true }),
    streamAndActions(arrangement, 500, { revert: true }),
  ]),
])
const shapes = []
for (const kind of ["empty-next", "partial-next", "empty-terminal", "all-loop", "all-bounded", "prefilled-all", "named-timeout", "invalid-cursor", "session-not-found"] as const) shapes.push(await pageShape(kind))
const crosses = []
for (const arrangement of arrangements) for (const example of matrix) for (const wrong of example.wrong) {
  for (const ingress of ["before-read", "already-handed", "after-fetch-entry"]) crosses.push(await crossing(arrangement, example, wrong, ingress))
}
const cursorRevert = [await cursorAfterRevert(false), await cursorAfterRevert(true)]
const resident = await fullyResident()
const interrupt = await Promise.all(arrangements.map(actualInterruptEffect))
const emptyNewest = await emptyNewestCounterfactual()
writeFileSync(output, JSON.stringify({ measurements, specials, shapes, crosses, cursorRevert, resident, interrupt, emptyNewest }, null, 2))
assert(measurements.every((result) => result.pass), "steady streaming scenario deviated")
assert(specials.every((result) => result.pass), "switch/reconnect/revert scenario deviated")
assert(crosses.length === 72 && crosses.every((result) => result.pass), "one of the prior crossing classes regressed")
assert.deepEqual(shapes[0].requests, ["history/0", "history/0"])
assert.deepEqual(shapes[1].requests, ["history/0", "history/1"])
assert.deepEqual(shapes[2].requests, ["history/0"])
assert.deepEqual(shapes[3].requests, Array(6).fill("history/0"))
assert.deepEqual(shapes[4].outcome, ["InvalidCursorError"])
assert.deepEqual(shapes[5].rows, [...older.map((message) => message.id), ...visibleA.map((message) => message.id)])
assert.equal(shapes[6].manualRetry, true)
assert(shapes[6].failures.every((failure) => failure.startsWith("HistoryReadTimeout:")))
assert.equal(shapes[7].manualRetry, true)
assert.equal(shapes[8].missing, false) // Older loadMore propagates 404 without evictMissing.
assert.deepEqual(cursorRevert.map((item) => item.pass), [false, true])
assert.equal(resident.pass, true)
assert(interrupt.every((item) => item.pass), "interrupt echo timing or terminal marker diverged")
