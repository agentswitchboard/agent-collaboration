import assert from "node:assert/strict"
import { writeFileSync } from "node:fs"
import { makeClient } from "../followup-barrier"
import { HistoryShim, sessionID, tailID, pageRows, lastPage, pages, type Mode, type ProfileName, type BulkPolicy } from "./history-shim"

const delta = (value: number): number => Math.round(value * 10) / 10
const directory = "/synthetic"
const fallback = (path: string): Response => {
  if (path === "/api/location") return Response.json({ directory })
  if (path === "/api/session/active") return Response.json({ data: {} })
  if (path === "/api/project") return Response.json([])
  if (path === "/api/vcs") return Response.json({ location: { directory }, data: {} })
  return Response.json({ data: { id: sessionID, location: { directory }, time: { created: 1, updated: 1 } } })
}

async function traverse(mode: Mode, profile: ProfileName, policy: BulkPolicy, cadence: number): Promise<Record<string, unknown>> {
  const shim = new HistoryShim({ mode, profile, policy })
  const client = makeClient(async (input, init) => await shim.route(input, init) ?? fallback(new URL(String(input)).pathname))
  let timer: ReturnType<typeof setInterval> | undefined
  try {
    await shim.ready()
    await client.data.session.sync(sessionID)
    await client.data.session.message.sync(sessionID)
    timer = setInterval(() => shim.offerLive(), 40)
    await Bun.sleep(750)
    const start = shim.now()
    const reads: Record<string, unknown>[] = []
    for (let page = 1; page <= lastPage; page++) {
      // Intents are generated at a fixed nominal rate, and a new load waits until the previous store publication settles.
      const due = start + (page - 1) * cadence
      await Bun.sleep(Math.max(0, due - shim.now()))
      const asked = shim.now()
      await client.data.session.message.loadMore(sessionID)
      const committed = shim.now()
      const retained = client.data.session.message.list(sessionID)
      assert.equal(retained.length, (page + 1) * pageRows, `stock merge lost or invented a row at page ${page}`)
      assert.equal(retained[0]?.id, pages[page].rows[0].id)
      reads.push({ page, bytes: pages[page].bytes, missWait: delta(committed - asked), slip: delta(committed - due), committed: delta(committed - start) })
    }
    const retained = client.data.session.message.list(sessionID)
    const unique = new Set(retained.map((row) => row.id)).size
    const tail = client.data.session.message.get(sessionID, tailID)
    const content = tail?.type === "assistant" && tail.content[0]?.type === "text" ? tail.content[0].text : ""
    const fragments = [...content.matchAll(/LX([0-9]{4})/g)].map((match) => Number(match[1]))
    assert(fragments.every((fragment, index) => fragment === index + 1))
    assert.equal(unique, 2000)
    return { mode, profile, policy, cadence, count: reads.length, fullElapsed: delta(shim.now() - start), peakShimPages: shim.peakCachePages, clientRows: retained.length, fragments: fragments.length, readOver100: reads.filter((read) => Number(read.missWait) > 100).length, maxWait: Math.max(...reads.map((read) => Number(read.missWait))), reads }
  } finally { if (timer) clearInterval(timer); client.dispose(); shim.close() }
}

async function sparseHome(): Promise<Record<string, unknown>> {
  const shim = new HistoryShim({ mode: "ahead1", profile: "fast", policy: "cap" })
  let simulated = 0
  const client = makeClient(async (input, init) => {
    const url = new URL(String(input))
    if (url.searchParams.get("limit") === "200") {
      simulated++
      return Response.json({ data: [pages.at(-1)?.rows[0]], cursor: {} })
    }
    return await shim.route(input, init) ?? fallback(url.pathname)
  })
  try {
    await shim.ready()
    await client.data.session.sync(sessionID)
    await client.data.session.message.sync(sessionID)
    await client.data.session.message.loadMore(sessionID, { all: true, signal: new AbortController().signal })
    const rows = client.data.session.message.list(sessionID)
    const outcome = { requests: simulated, first: rows[0]?.id, second: rows[1]?.id, rows: rows.length, canPage: client.data.session.message.more(sessionID) }
    assert.equal(rows.length, 21)
    assert.equal(outcome.first, "msg_hist_0000")
    assert.equal(outcome.canPage, false)
    return outcome
  } finally { client.dispose(); shim.close() }
}

const output = process.argv[2]
assert(output)
const sparse = await sparseHome()
const cases = await Promise.all([
  traverse("ahead3", "phone", "cap", 500),
  traverse("ahead10", "phone", "cap", 500),
  traverse("ahead3", "phone", "cap", 150),
  traverse("ahead10", "phone", "cap", 150),
  traverse("ahead10", "phone", "full", 150),
  traverse("ahead3", "fast", "cap", 150),
])
writeFileSync(output, JSON.stringify({ sparse, cases }, null, 2))
