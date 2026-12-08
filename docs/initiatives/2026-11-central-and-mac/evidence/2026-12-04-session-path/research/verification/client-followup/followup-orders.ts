import assert from "node:assert/strict"
import { writeFileSync } from "node:fs"
import { assistant, ev, SESSION, text, tool, user, type Msg } from "../client-probes/code/lib"
import { afterRows, baseRows, busy, connectFence, listReply, LocalEventStream, location, makeClient, page, PublicationFence, until, type ClientHarness, type DrainMode } from "./followup-barrier"

const assistantID = "msg_0020"
const toolID = "tool_fixture"
const reasoning = (value: string): Msg => ({ type: "reasoning", text: value, time: { created: 1 } })
const running = (output: string): Msg => ({ ...tool(toolID, "running"), state: { status: "running", input: { command: "echo fixture" }, metadata: { output } } })
const row = (...parts: Msg[]): Msg[] => [baseRows[0], assistant(assistantID, parts)]
const step = (type: string, data: Msg): Msg => ev(type, { assistantMessageID: assistantID, ...data })
const getRows = (client: ClientHarness): Msg[] => JSON.parse(JSON.stringify(client.data.session.message.list(SESSION)))
const line = (rows: readonly Msg[]): string => rows[1]?.content.map((part: Msg) => part.text).join("|") ?? ""
const toolOutput = (rows: readonly Msg[]): string => rows[1]?.content[0]?.state?.metadata?.output ?? ""
const ids = (rows: readonly Msg[]): string => rows.map((message) => message.id).join(",")
const pageApplied = (fence: PublicationFence): number => fence.trace.filter((record) => record.kind === "release").length
const readCount = (fence: PublicationFence): number => fence.trace.filter((record) => record.kind === "read").length

interface Example {
  readonly name: string
  readonly before: Msg[]
  readonly after: Msg[]
  readonly event: Msg
  readonly read: (rows: readonly Msg[]) => string
  readonly wrongOrders: readonly string[]
}

const examples: readonly Example[] = [
  { name: "text append", before: baseRows, after: afterRows, event: step("session.text.delta", { ordinal: 0, delta: "B" }), read: line, wrongOrders: ["stale-after-event", "fresh-before-event"] },
  { name: "reasoning append", before: row(reasoning("A")), after: row(reasoning("AB")), event: step("session.reasoning.delta", { ordinal: 0, delta: "B" }), read: line, wrongOrders: ["stale-after-event", "fresh-before-event"] },
  { name: "reasoning start", before: row(reasoning("A")), after: row(reasoning("A"), reasoning("")), event: step("session.reasoning.started", { ordinal: 1 }), read: line, wrongOrders: ["stale-after-event", "fresh-before-event"] },
  { name: "tool progress", before: row(running("A")), after: row(running("AB")), event: step("session.tool.progress", { id: toolID, metadata: { output: "AB" } }), read: toolOutput, wrongOrders: ["stale-after-event"] },
  { name: "second-device committed revert", before: baseRows, after: [baseRows[0]], event: ev("session.revert.committed", { to: assistantID }), read: ids, wrongOrders: ["stale-after-event"] },
]

async function openMessages(client: ClientHarness, fence: PublicationFence): Promise<void> {
  await fence.ready()
  await client.data.session.sync(SESSION)
  await client.data.session.message.sync(SESSION)
  await until(() => pageApplied(fence) >= 1, "initial read did not finish")
}

async function coverWrongOrder(example: Example, previousOrder: string, ingress: string, flushInterval?: number, hog = 0, mode?: DrainMode): Promise<Record<string, unknown>> {
  let hold = false
  const permit = Promise.withResolvers<void>()
  const bodyCalled = Promise.withResolvers<void>()
  const fence = new PublicationFence((_request, prefix) => page(prefix === 0 ? example.before : example.after), {
    flushInterval, mode, busyBeforeText: hog,
    bodyGate: async (): Promise<void> => {
      if (hold) { bodyCalled.resolve(); await permit.promise }
    },
  })
  const client = connectFence(fence, flushInterval)
  try {
    await openMessages(client, fence)
    hold = true
    const previous = readCount(fence)
    if (ingress !== "after-cut") {
      fence.offer([example.event])
      if (ingress === "already-reduced") await until(() => client.afterBatch.has(example.event.id), "event not reduced")
      if (hog) busy(hog)
    }
    client.data.session.message.invalidate(SESSION)
    const reading = client.data.session.message.sync(SESSION)
    await until(() => readCount(fence) > previous, "stock read did not start")
    if (ingress === "after-cut") fence.offer([example.event])
    await bodyCalled.promise
    const appliedBeforeBody = client.afterBatch.has(example.event.id)
    // A pending SSE frame that should have drained is already observable here, before body release.
    const observedBeforeRead = example.read(getRows(client))
    permit.resolve()
    await reading
    await until(() => client.afterBatch.has(example.event.id), "event not reduced after release")
    const actual = example.read(getRows(client))
    const expected = example.read(example.after)
    const beforeBodyExpected = ingress !== "after-cut"
    return { example: example.name, previousOrder, ingress, flush: flushInterval ?? "default-10", mode: mode ?? "zero-buffer-timer", busyMilliseconds: hog, appliedBeforeBody, observedBeforeRead, actual, expected, pass: actual === expected && appliedBeforeBody === beforeBodyExpected }
  } finally { client.dispose() }
}

async function bodyDelayCounterexample(mode: DrainMode): Promise<Record<string, unknown>> {
  const early = await coverWrongOrder(examples[0], "fresh-before-event", "already-handed", undefined, 0, mode)
  if (mode === "short-timer") return early
  throw new Error(`unsupported mode ${mode}`)
}

async function bodyHandoff(mode: DrainMode, flushInterval?: number): Promise<Record<string, unknown>> {
  let hold = false
  const gotText = Promise.withResolvers<void>()
  const releaseText = Promise.withResolvers<void>()
  const change = examples[0].event
  const fence = new PublicationFence((_read, prefix) => page(prefix === 0 ? baseRows : afterRows), {
    mode, flushInterval, bodyGate: async (): Promise<void> => { if (hold) { gotText.resolve(); await releaseText.promise } },
  })
  const client = connectFence(fence, flushInterval)
  try {
    await openMessages(client, fence)
    hold = true
    client.data.session.message.invalidate(SESSION)
    const reading = client.data.session.message.sync(SESSION)
    await gotText.promise
    fence.offer([change])
    if (mode === "fetch-timer") await until(() => client.afterBatch.has(change.id), "negative did not overtake body")
    const whileHeld = line(getRows(client))
    releaseText.resolve()
    await reading
    await until(() => client.afterBatch.has(change.id), "pending event did not finish")
    return { mode, flush: flushInterval ?? "default-10", whileHeld, final: line(getRows(client)), pass: whileHeld === "A" && line(getRows(client)) === "AB" }
  } finally { client.dispose() }
}

async function severalEvents(): Promise<Record<string, unknown>> {
  const chunks = [
    [step("session.text.delta", { ordinal: 0, delta: "B" }), step("session.reasoning.started", { ordinal: 0 })],
    [step("session.reasoning.delta", { ordinal: 0, delta: "R" }), step("session.text.delta", { ordinal: 0, delta: "C" })],
    [step("session.reasoning.ended", { ordinal: 0, text: "RR" }), step("session.text.delta", { ordinal: 0, delta: "D" })],
  ]
  let hold = false
  const atBody = Promise.withResolvers<void>()
  const body = Promise.withResolvers<void>()
  const screen = (client: ClientHarness): string => line(getRows(client))
  const fence = new PublicationFence((_read, prefix) => page(
    prefix === 0 ? baseRows : prefix === 2 ? row(text("ABC"), reasoning("R")) : row(text("ABCD"), reasoning("RR")),
  ), { busyBeforeText: 30, bodyGate: async (): Promise<void> => { if (hold) { atBody.resolve(); await body.promise } } })
  const client = connectFence(fence)
  try {
    await openMessages(client, fence)
    fence.offer(chunks[0]); fence.offer(chunks[1])
    hold = true
    client.data.session.message.invalidate(SESSION)
    const read = client.data.session.message.sync(SESSION)
    fence.offer(chunks[2])
    busy(35)
    await atBody.promise
    const cut = screen(client)
    body.resolve()
    await read
    await until(() => client.afterBatch.has(chunks[2][1].id), "last event did not finish")
    const actual = screen(client)
    return { events: 6, preCut: 4, postCut: 2, cut, actual, pass: cut === "ABC|R" && actual === "ABCD|RR", trace: fence.trace }
  } finally { client.dispose() }
}

async function olderDuringRevert(mode: DrainMode, all: boolean, revertFirst: boolean, cancel = false, gapBeforeRegistration = false): Promise<Record<string, unknown>> {
  const start = user("msg_0001", "keep")
  const removed = user("msg_0002", "remove")
  const middle = user("msg_0003", "remove too")
  const newest = user("msg_0004", "remove last")
  const revert = ev("session.revert.committed", { to: removed.id })
  const nextIsWaiting = Promise.withResolvers<void>()
  const release = Promise.withResolvers<void>()
  const continuationRequested = Promise.withResolvers<void>()
  const registerContinuation = Promise.withResolvers<void>()
  const abort = new AbortController()
  const blockedCursor = all && !revertFirst ? "cursor-last" : "cursor-top"
  const fence = new PublicationFence((read, prefix) => {
    if (!read.cursor) return page([newest], "cursor-top")
    if (read.cursor === "cursor-last") return page([start])
    if (prefix > 0) return page([start])
    return all ? page([removed, middle], "cursor-last") : page([start, removed, middle])
  }, { mode, bodyGate: async (read): Promise<void> => {
    if (read.cursor === blockedCursor) { nextIsWaiting.resolve(); await release.promise }
  } })
  const client = gapBeforeRegistration ? makeClient(async (input, init) => {
    if (new URL(String(input)).searchParams.get("cursor") === "cursor-last") {
      continuationRequested.resolve()
      await registerContinuation.promise
    }
    return fence.fetch(input, init)
  }) : connectFence(fence)
  try {
    await openMessages(client, fence)
    if (revertFirst) fence.offer([revert])
    const read = client.data.session.message.loadMore(SESSION, { all, signal: abort.signal })
    if (gapBeforeRegistration) {
      await continuationRequested.promise
      fence.offer([revert])
      if (mode === "cohort-only") await until(() => client.afterBatch.has(revert.id), "negative revert did not overtake the fold")
      else {
        await until(() => fence.trace.some((entry) => entry.kind === "continuation-reserved"), "continuation not reserved")
        assert(!client.afterBatch.has(revert.id), "revert escaped between HTTP requests")
      }
      registerContinuation.resolve()
    }
    await nextIsWaiting.promise
    if (!revertFirst && !gapBeforeRegistration) fence.offer([revert])
    if (cancel) abort.abort()
    release.resolve()
    await read
    await until(() => client.afterBatch.has(revert.id), "revert did not finish")
    const actual = ids(getRows(client))
    return { mode, all, revertFirst, cancel, gapBeforeRegistration, actual, expected: cancel ? "" : start.id, pass: actual === (cancel ? "" : start.id), trace: fence.trace }
  } finally { client.dispose() }
}

const approval = { id: "per_fixture", sessionID: SESSION, action: "bash", patterns: ["fixture"], metadata: {}, always: [], time: { created: 1 } }
const form = { id: "frm_fixture", sessionID: SESSION, title: "Fixture", questions: [], time: { created: 1 } }
const input = { id: "msg_0030", type: "user", sessionID: SESSION, delivery: "queue", time: { created: 1 }, payload: { text: "fixture remote input" } }
const add = [ev("permission.asked", approval), { ...ev("form.created", { form }), location }, ev("session.inbox.enqueued", { inboxID: input.id, item: { type: "user", delivery: "queue", payload: input.payload } })]
const remove = [ev("permission.replied", { sessionID: SESSION, requestID: approval.id, decision: "once" }), ev("form.cancelled", { sessionID: SESSION, id: form.id }), ev("session.inbox.delivered", { inboxID: input.id })]

async function sideLists(change: string, beforeRead: boolean, mode: DrainMode): Promise<Record<string, unknown>> {
  const settling = change === "settles"
  const events = settling ? remove : add
  let held = false
  const gates = Promise.withResolvers<void>()
  const readFlags = new Set<string>()
  const fence = new PublicationFence((request, prefix) => {
    if (request.resource === "messages") return page(baseRows)
    const present = settling ? prefix === 0 : prefix > 0
    const item = request.resource === "permissions" ? approval : request.resource === "forms" ? form : input
    return listReply(present ? [item] : [])
  }, { mode, bodyGate: async (read): Promise<void> => { if (held) { readFlags.add(read.resource); await gates.promise } } })
  const client = connectFence(fence)
  try {
    await openMessages(client, fence)
    const session = client.data.session
    const sync = (): Promise<unknown> => Promise.all([session.permission.sync(SESSION), session.form.sync(SESSION), session.pending.sync(SESSION)])
    await sync()
    await until(() => pageApplied(fence) >= 2, "initial lists did not publish")
    held = true
    if (beforeRead) fence.offer(events)
    session.permission.invalidate(SESSION); session.form.invalidate(SESSION); session.pending.invalidate(SESSION)
    const reading = sync()
    await until(() => readFlags.size === 3, "three list bodies did not arrive")
    if (!beforeRead) fence.offer(events)
    if (mode === "fetch-timer" && !beforeRead) await until(() => client.afterBatch.has(events.at(-1)?.id ?? ""), "negative list did not race")
    gates.resolve()
    await reading
    await until(() => events.every((event) => client.afterBatch.has(event.id)), "list events did not arrive")
    const actual = [session.permission.list(SESSION)?.length, session.form.list(SESSION)?.length, session.pending.list(SESSION).length]
    const expected = settling ? [0, 0, 0] : [1, 1, 1]
    return { change, beforeRead, mode, actual, expected, pass: String(actual) === String(expected) }
  } finally { client.dispose() }
}

async function prefetchCounterexample(): Promise<Record<string, unknown>> {
  const stream = new LocalEventStream(3)
  const req = new Request("http://fixture.invalid/api/event")
  const sse = stream.open(req)
  const connect = Promise.withResolvers<void>()
  const delayed = makeClient(async (input) => {
    const path = new URL(String(input)).pathname
    if (path === "/api/event") { await connect.promise; return sse }
    if (path === "/api/session/active") return Response.json({ data: {} })
    if (path === "/api/location") return Response.json(location)
    if (path === "/api/project") return Response.json([])
    return Response.json({ location, data: {} })
  })
  const event = examples[0].event
  try {
    await stream.ready()
    const ticket = stream.offer([event])
    await stream.drain(ticket, 10)
    const appliedAtDrain = delayed.afterBatch.has(event.id)
    connect.resolve()
    await until(() => delayed.afterBatch.has(event.id), "prefetched event did not eventually reduce")
    return { highWaterMark: 3, pulledAfter: stream.pulledAfter, ticket, appliedAtDrain, appliedAfterClientRead: delayed.afterBatch.has(event.id) }
  } finally { delayed.dispose() }
}

async function cancelBeforePull(): Promise<Record<string, unknown>> {
  const stream = new LocalEventStream(0)
  const request = new AbortController()
  stream.open(new Request("http://fixture.invalid/api/event", { signal: request.signal }))
  const ticket = stream.offer([examples[0].event])
  const drain = stream.drain(ticket, 10)
  request.abort()
  await assert.rejects(drain, /stream closed/)
  return { ticket, pulledAfter: stream.pulledAfter, rejected: true }
}

async function identicalPagePlugin(): Promise<Record<string, unknown>> {
  const fence = new PublicationFence(() => page(baseRows), { mode: "post-reducer" })
  const client = connectFence(fence)
  try {
    await openMessages(client, fence)
    const eventsBefore = client.afterBatch.size
    const observerBefore = client.readSnapshots.length
    const initial = getRows(client)
    const read = readCount(fence)
    client.data.session.message.invalidate(SESSION)
    await client.data.session.message.sync(SESSION)
    const stockRead = readCount(fence) === read + 1
    assert.deepEqual(getRows(client), initial)
    // Same method a plugin can start and await. An invalidation forces it past the cached no-op.
    client.data.session.message.invalidate(SESSION)
    await client.data.session.message.sync(SESSION)
    const ownRead = readCount(fence) === read + 2
    const same = JSON.stringify(getRows(client)) === JSON.stringify(initial)
    return { stockRead, ownRead, same, extraEvents: client.afterBatch.size - eventsBefore, extraReactiveChanges: client.readSnapshots.length - observerBefore }
  } finally { client.dispose() }
}

const orders = []
const underLoad = []
for (const example of examples) for (const order of example.wrongOrders) {
  for (const ingress of ["already-reduced", "already-handed", "after-cut"]) {
    orders.push(await coverWrongOrder(example, order, ingress))
    orders.push(await coverWrongOrder(example, order, ingress, 0, 22))
  }
  underLoad.push(await coverWrongOrder(example, order, "already-handed", undefined, 85))
  underLoad.push(await coverWrongOrder(example, order, "after-cut", undefined, 85))
}
const plugin = []
for (const ingress of ["already-handed", "after-cut"]) plugin.push(await coverWrongOrder(examples[0], "fresh-before-event", ingress, undefined, 0, "post-reducer"))
const streams = await severalEvents()
const older = []
for (const all of [false, true]) for (const revertFirst of [false, true]) older.push(await olderDuringRevert("zero-buffer-timer", all, revertFirst))
older.push(await olderDuringRevert("zero-buffer-timer", true, false, true))
older.push(await olderDuringRevert("cohort-only", true, false))
older.push(await olderDuringRevert("cohort-only", true, false, false, true))
older.push(await olderDuringRevert("zero-buffer-timer", true, false, false, true))
const lists = []
for (const change of ["arrives", "settles"]) {
  for (const first of [true, false]) lists.push(await sideLists(change, first, "zero-buffer-timer"))
  lists.push(await sideLists(change, false, "fetch-timer"))
}
const shortTimer = await bodyDelayCounterexample("short-timer")
const body = [await bodyHandoff("zero-buffer-timer"), await bodyHandoff("fetch-timer"), await bodyHandoff("fetch-timer", 0)]
const prefetch = await prefetchCounterexample()
const cancelledStream = await cancelBeforePull()
const identical = await identicalPagePlugin()

const destination = process.argv[2]
assert(destination)
writeFileSync(destination, JSON.stringify({ orders, underLoad, streams, older, lists, shortTimer, body, prefetch, cancelledStream, plugin, identical }, null, 2))
assert(orders.every((item) => item.pass === true) && orders.length === 48)
assert(underLoad.every((item) => item.pass === true) && underLoad.length === 16)
assert(plugin.every((item) => item.pass === true))
assert.equal(streams.pass, true)
assert.deepEqual(older.map((item) => item.pass), [true, true, true, true, true, true, false, true])
assert.deepEqual(lists.map((item) => item.pass), [true, true, false, true, true, false])
assert.equal(shortTimer.pass, false)
assert.deepEqual(body.map((item) => item.pass), [true, false, false])
assert.equal(prefetch.appliedAtDrain, false)
assert.deepEqual(identical, { stockRead: true, ownRead: true, same: true, extraEvents: 0, extraReactiveChanges: 0 })
