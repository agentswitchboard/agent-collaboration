import assert from "node:assert/strict"
import { appendFileSync, cpSync, existsSync, mkdirSync, readFileSync, realpathSync, symlinkSync, writeFileSync } from "node:fs"
import { loadavg } from "node:os"
import { dirname, join, resolve } from "node:path"

type Json = Record<string, any>
type CheckResult = { readonly id: string; readonly result: "PASS" | "FAIL" | "BLOCKED" | "REVIEW"; readonly evidence: string }
interface Job { readonly name: string; readonly script: string; readonly args?: readonly string[]; readonly groups: readonly string[] }
interface Receipt { readonly name: string; readonly code: number; readonly elapsed: number; readonly log: string; readonly output: string }

const root = import.meta.dirname
const experiments = resolve(root, "../..")
const pinned = "/Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode"
const targetName = process.argv[2] ?? "pin"
const tier = process.argv[3] ?? "data"
const stress = process.argv.includes("--stress")
assert(tier === "data" || tier === "native", "Usage: bun run.ts [pin|upstream|absolute source path] [data|native] [--stress]")
const vendor = realpathSync(targetName === "pin" ? pinned : targetName === "upstream" ? join(root, "upstream/source") : targetName)
const head = targetName === "pin" ? "521ceac004e59fbbfca0929596107cd8430f2b26"
  : targetName === "upstream" ? JSON.parse(readFileSync(join(root, "upstream/head.json"), "utf8")).sha : null
const bundle = join(root, "runs", `${targetName === "pin" || targetName === "upstream" ? targetName : "custom"}-${tier}-${stress ? "stress-" : ""}${Date.now()}`)
const mirror = join(bundle, "drivers")
mkdirSync(mirror, { recursive: true })
const packages = join(vendor, "packages")
const dependencyLookup = join(packages, "tui/node_modules")
if (existsSync(dependencyLookup)) symlinkSync(dependencyLookup, join(mirror, "node_modules"))
const start = performance.now()
const originalLoad = loadavg()

function copy(relative: string): string {
  const destination = join(mirror, relative)
  mkdirSync(dirname(destination), { recursive: true })
  const nativeFile = relative.endsWith(".ts") || relative.endsWith(".tsx")
  const source = join(experiments, relative)
  if (nativeFile) writeFileSync(destination, readFileSync(source, "utf8").replaceAll(pinned, vendor))
  else cpSync(source, destination)
  return destination
}

async function command(name: string, cmd: string[], options: { cwd?: string; expectedOutput?: string } = {}): Promise<Receipt> {
  const log = join(bundle, `${name}.log`)
  const begin = performance.now()
  const processRun = Bun.spawn(cmd, { cwd: options.cwd ?? bundle, stdout: "pipe", stderr: "pipe", env: { ...Bun.env, TMPDIR: join(bundle, "tmp") } })
  const [stdout, stderr, code] = await Promise.all([new Response(processRun.stdout).text(), new Response(processRun.stderr).text(), processRun.exited])
  writeFileSync(log, [cmd.join(" "), stdout, stderr, `exit ${code}`].join("\n"))
  return { name, code, elapsed: Math.round(performance.now() - begin), log, output: options.expectedOutput ?? "" }
}

function read<T = Json>(receipt: Receipt): T {
  return JSON.parse(readFileSync(receipt.output, "utf8")) as T
}

mkdirSync(join(bundle, "tmp"), { recursive: true })

const manifest: readonly Job[] = [
  { name: "p1", script: "client-probes/code/p1-page-crossing.ts", groups: ["G01"] },
  { name: "p2", script: "client-probes/code/p2-repeats.ts", groups: ["G03"] },
  { name: "p5", script: "client-probes/code/p5-two-clocks.ts", groups: ["G07"] },
  { name: "p6", script: "client-probes/code/p6-error-names.ts", groups: ["G08"] },
  { name: "extended", script: "sol-client/page-cut.ts", groups: ["G04", "G05", "G06"] },
  { name: "fence", script: "sol-client/followup-orders.ts", groups: ["G02", "G09"] },
  { name: "round3", script: "sol-client/round3/run-data.ts", groups: ["G15", "G16", "G17"] },
  { name: "scroll", script: "sol-client/round4/run-data.ts", args: ["scroll", "phone", "cap"], groups: ["G18"] },
  { name: "home", script: "sol-client/round4/run-data.ts", args: ["home", "fast", "cap"], groups: ["G19"] },
  { name: "viewport", script: "sol-client/round5/run-regression.ts", groups: ["G20"] },
  { name: "contracts", script: "sol-client/round6/contract-extra.ts", groups: ["G10", "G11", "G21", "G22"] },
  { name: "candidate-edges", script: "sol-client/round6/candidate-edges.ts", groups: ["G18", "G26", "G27", "G28"] },
]
const jobs = stress ? manifest : manifest.filter((job) => job.name !== "scroll")

const count = (rows: readonly Json[], property = "pass"): number => rows.filter((row) => row[property] === true).length
const has = (value: unknown, needle: string): boolean => typeof value === "string" && value.includes(needle)

function evaluate(name: string, data: any): CheckResult[] {
  const check = (id: string, truth: boolean, evidence: string): CheckResult => ({ id, result: truth ? "PASS" : "FAIL", evidence })
  if (name === "p1") {
    const ordered = data.filter((row: Json) => row.order === "a")
    const stale = data.filter((row: Json) => row.order === "b")
    const duplicate = data.filter((row: Json) => row.order === "c" && row.case === "text.delta")
    return [check("G01", ordered.length === 5 && count(ordered, "finalOk") === 5 && stale.length === 5 && count(stale, "finalOk") === 0 && duplicate.length === 1 && duplicate[0].finalOk === false, "5/5 ordered; 5/5 stale controls fail; duplicate text diverges")]
  }
  if (name === "p2") return [check("G03", data.length === 10 && count(data, "ok") === 2 && data.some((row: Json) => has(row.case, "same event id") && row.ok === false) && data.some((row: Json) => has(row.case, "before tool.called") && row.ok === false), "two harmless repeats; eight intended wrong-order/repeat outcomes")]
  if (name === "p5") {
    const equal = data.filter((row: Json) => row.offsetMin === 0)
    return [check("G07", equal.length === 3 && count(equal, "ok") === 3 && data.length === 9 && count(data, "ok") === 5, "all equal clocks correct; four skew controls fail")]
  }
  if (name === "p6") {
    const named = data.filter((row: Json) => has(row.reply, "SessionNotFoundError") && (has(row.probe, "E1") || has(row.probe, "E2")))
    const generic = data.filter((row: Json) => has(row.reply, "404 NotFound") && (has(row.probe, "E1") || has(row.probe, "E2")))
    return [check("G08", data.length === 20 && named.length === 3 && named.every((row: Json) => row.missing && !row.sessionInfoHeld) && generic.length === 3 && generic.every((row: Json) => !row.missing && row.sessionInfoHeld) && data.some((row: Json) => has(row.reply, "PermissionNotFoundError") && row.permissionsLeft === 0) && data.some((row: Json) => has(row.reply, "FormAlreadySettledError") && row.formsLeft === 0) && data.some((row: Json) => has(row.reply, "503") && has(row.result, "UnexpectedStatus: 503")), "20 error fixtures, including exact tag versus generic/refusal controls")]
  }
  if (name === "extended") return [
    check("G04", data.lists.length === 8 && count(data.lists) === 6 && data.lists.filter((row: Json) => !row.pass).every((row: Json) => row.order === "stale-lists-last"), "6/8 permission/form orders; both stale-list controls diverge"),
    check("G05", data.older.length === 3 && count(data.older) === 2 && data.older.some((row: Json) => row.order === "revert-first" && !row.pass), "ordered and new-epoch rows pass; stale older page resurrects deleted row"),
    check("G06", data.remote.length === 3 && count(data.remote) === 2 && data.toolOutput.runningDisplay.length === 0 && data.toolOutput.replacement.output === "CD" && data.toolOutput.completed[0]?.text === "ABCD", "remote delivery crossing loses row once; metadata replacement and terminal visible content")]
  if (name === "fence") return [
    check("G02", data.orders.length === 48 && count(data.orders) === 48 && data.underLoad.length === 16 && count(data.underLoad) === 16 && !data.shortTimer.pass && data.prefetch.appliedAtDrain === false && data.body[0]?.pass === true && data.body.slice(1).every((row: Json) => row.pass === false), "64 real SSE orders pass; short timer, prefetch and early-body controls fail"),
    check("G09", data.plugin.length === 2 && count(data.plugin) === 2 && data.identical.extraEvents === 0 && data.identical.extraReactiveChanges === 0, "post-batch acknowledgement passes; identical stock publication produces no observable change")]
  if (name === "round3") return [
    check("G15", data.crosses.length === 72 && count(data.crosses) === 72 && data.resident.farReads === 0 && data.measurements.some((row: Json) => row.arrangement === "inside" && row.delay === 3000 && row.holds[0]?.peak > 100) && data.measurements.some((row: Json) => row.arrangement === "prefetch" && row.delay === 3000 && row.holds[0]?.peak < 20), "72 exact cuts; far-in-fence control queues live, resident traversal makes zero far reads"),
    check("G16", data.cursorRevert[0]?.pass === false && data.cursorRevert[1]?.pass === true && data.emptyNewest.after.length === 0 && data.specials.filter((row: Json) => row.options.reconnect).length === 3 && data.specials.filter((row: Json) => row.options.reconnect).every((row: Json) => row.far.some((item: Json) => item.kind === "late-page-discarded")), "offset skips survivor; stable anchor succeeds; old link replies discarded"),
    check("G17", data.interrupt.length === 3 && count(data.interrupt) === 3 && data.shapes[3]?.requests?.length === 6 && data.shapes[6]?.manualRetry && data.shapes[2]?.manualRetry === false, "action acknowledgement vs fenced effect; all-loop and false terminal controls; timeout retries")]
  if (name === "scroll") return [check("S01", data.results.length === 42 && data.results.every((row: Json) => row.distinct && row.tailPrefixExact) && data.results.some((row: Json) => row.mode === "horizon" && row.starts === 2 && row.viewed.length === 3), "42 exact phone scroll journeys; fixed horizon exposes only its advertised range")]
  if (name === "home") return [check("G19", data.results.length === 12 && data.results.filter((row: Json) => !row.returns && row.mode !== "horizon").every((row: Json) => row.firstTime !== null && row.loaded === 2000) && data.results.some((row: Json) => row.mode === "horizon" && !row.returns && row.firstTime === null) && data.results.some((row: Json) => row.mode === "edge" && !row.returns && has(row.firstOutcome, "still loading")), "true-head direct/retry; artificial horizon control does not reach origin")]
  if (name === "viewport") {
    const byName = Object.fromEntries(data.map((row: Json) => [row.scenario, row]))
    return [check("G20", data.length === 8 && count(data) === 8 && byName["hint-early"].firstOutcome === "tail-intent" && byName["hint-early"].retryRows === 40 && byName["hint-late"].movements.length === 1 && byName["wrong-session"].firstOutcome === "ok" && byName.revert.retryRows === 3, "8 controller cases, late-cancel fails as intended and early refusal can retry")]
  }
  if (name === "candidate-edges") {
    const [direct, adapted] = data.openPart
    const [unfenced, fenced] = data.nested
    return [
      check("G18", !data.horizon.before && data.horizon.automaticRequests === 0, "stock scroll obeys advertised terminal cursor even after background coverage advances"),
      check("G26", direct.whileLive === "THE-LIVE-PREFIX" && adapted.whileLive === "THE-LIVE-PREFIX" && direct.end === "THE-LIVE-PREFIX", "empty open part receives delta; alternate omit-and-start projection retains live text"),
      check("G27", !data.horizon.before && data.horizon.automaticRequests === 0 && data.horizon.refreshed && data.horizon.loaded.length === 2, "moving horizon remains invisible without read; pin supports explicit newest refresh to reopen cursor"),
      check("G28", !unfenced.nested && !fenced.nested && unfenced.final === null, `pin has no hidden issued single-message GET; candidate nested=${unfenced.nested}, early=${unfenced.final}, fenced=${fenced.final}`)]
  }
  const byAdmission = Object.fromEntries(data.admissions.map((row: Json) => [row.order, row]))
  const byReopen = data.reopen
  return [
    check("G10", data.admissions.length === 3 && data.admissions.every((row: Json) => row.whileHeld.requests.length === 1 && row.whileHeld.prepared.length === 1 && row.whileHeld.optimistic && row.requests.length === 2 && row.responses[1] === "resolved"), "deliberately blocked first reply blocks second prepare/POST; resolving or refusing releases it"),
    check("G11", byAdmission["ordered-accept"].kept && byAdmission["ordered-accept"].responses[0] === "resolved" && byAdmission["echo-then-reject"].responses[0] === "BadRequest" && byAdmission["echo-then-reject"].kept && !byAdmission["reject-before-echo"].kept, "acknowledged rejection contradiction, and unacknowledged rollback distinguished"),
    byReopen.length === 3 && byReopen.every((row: Json) => row.epoch === 4 && row.position === 17 && row.cold.length === 2 && row.held.length === 3 && row.tail === "OLD CURRENT ") && byReopen[0].returned.length === 3 && byReopen[1].returned.length === 3
      ? { id: "G21", result: "REVIEW", evidence: "disk/suffix correct; overlapping newest now preserves older row; review prior no-reread rule" }
      : check("G21", byReopen.length === 3 && byReopen.every((row: Json) => row.epoch === 4 && row.position === 17 && row.cold.length === 2 && row.held.length === 3 && row.tail === "OLD CURRENT ") && byReopen[0].returned.length === 3 && byReopen[1].returned.length === 2, "disk cut reopens; same-epoch suffix keeps older row; forced reread drops it"),
    check("G22", byReopen.every((row: Json) => row.staleInterrupt === "BadRequest" && row.farActions === 0 && row.resolvedPermissions === 0) && byReopen[0].pendingWithoutAuthority === 0 && byReopen[2].pendingWithoutAuthority === 1, "cached permission exposure is detectable; local stale interrupt stays refused")]
}

async function dataTier(): Promise<{ receipts: Receipt[]; results: CheckResult[] }> {
  const dependencies = ["client-probes/code/lib.ts", "sol-client/followup-barrier.ts", "sol-client/round3/slow-page-shim.ts", "sol-client/round3/wire-fixture.ts", "sol-client/round4/history-shim.ts", "sol-client/round5/native-wire.ts", "sol-client/round5/read-intent.ts"]
  dependencies.forEach(copy)
  const receipts = await Promise.all(jobs.map((job) => {
    const script = copy(job.script)
    const output = join(bundle, `${job.name}.json`)
    return command(job.name, [process.execPath, "--conditions=browser", script, output, ...(job.args ?? [])], { cwd: dirname(script), expectedOutput: output })
  }))
  const results: CheckResult[] = []
  for (const [index, receipt] of receipts.entries()) {
    const job = jobs[index]
    if (receipt.code !== 0 || !existsSync(receipt.output)) {
      const log = readFileSync(receipt.log, "utf8")
      const blocked = /Cannot find (?:module|package)|Could not resolve|Export named .* not found|MODULE_NOT_FOUND|is not a function/.test(log)
      results.push(...job.groups.map((id) => ({ id, result: blocked ? "BLOCKED" as const : "FAIL" as const, evidence: `${job.name} driver exit ${receipt.code}; see ${job.name}.log` })))
      continue
    }
    try { results.push(...evaluate(job.name, read(receipt))) }
    catch (error) { results.push(...job.groups.map((id) => ({ id, result: "FAIL" as const, evidence: `${job.name} could not parse its expected receipt: ${String(error)}` }))) }
  }
  return { receipts, results }
}

async function nativeTier(): Promise<{ receipts: Receipt[]; results: CheckResult[] }> {
  // Native checks use the two compiled vendor probes only where the source pin matches. The upgraded path still runs the portable data tier.
  const results: CheckResult[] = []
  const receipts: Receipt[] = []
  if (targetName !== "pin") return { receipts, results: [{ id: "G12–G14, G20, G23–G25", result: "BLOCKED", evidence: "Native fixture target selected for pin; rebuild and wire candidate separately" }] }
  const caseRoot = join(mirror, "client-probes/code/tui")
  const baseRunner = copy("client-probes/code/tui/run.sh")
  copy("client-probes/code/tui/pane-watch.ts")
  const nativeBase = join(bundle, "base-tui")
  mkdirSync(nativeBase)
  symlinkSync(join(experiments, "client-probes/out/tui/bin-probe"), join(nativeBase, "bin-probe"))
  const partial = copy("sol-client/round5/run-native.sh")
  const round5Root = dirname(partial)
  mkdirSync(join(round5Root, "native"), { recursive: true })
  symlinkSync(join(experiments, "sol-client/round5/native/bin-frames"), join(round5Root, "native/bin-probe"))
  const openDriver = copy("sol-return/round2/drive.ts")
  mkdirSync(join(dirname(openDriver), "native"), { recursive: true })
  symlinkSync(join(experiments, "sol-return/round2/native/bin-reopen"), join(dirname(openDriver), "native/bin-reopen"))
  // Separate tmux roots for parallel runs, and the short control runs before the long TUI tab trace completes.
  const baseRoots = (scenario: string): string => {
    const isolated = join(bundle, `base-${scenario}`)
    mkdirSync(isolated)
    symlinkSync(join(nativeBase, "bin-probe"), join(isolated, "bin-probe"))
    return isolated
  }
  const commands: Array<Promise<Receipt>> = [
    command("native-interrupt", ["zsh", baseRunner, baseRoots("p4"), "p4", "45"], { cwd: caseRoot }),
    command("native-tabs", ["zsh", baseRunner, baseRoots("p7"), "p7", "45"], { cwd: caseRoot }),
    command("native-base-end", ["zsh", partial, "one-phone-base", "gate"]),
    command("native-owned-end", ["zsh", partial, "one-phone-owned", "gate"]),
    command("native-stock-click", ["zsh", partial, "one-fast-mousewidget", "gate"]),
    command("native-offline-suffix", [process.execPath, openDriver, "older-stream", "known", "suffix"]),
    command("native-reopen-reload", [process.execPath, openDriver, "older", "known", "suffix"]),
    command("native-stale-control", [process.execPath, openDriver, "stale-controls", "known", "suffix"]),
    command("native-stale-running", [process.execPath, openDriver, "stale-running", "known", "suffix"]),
    command("native-cold", [process.execPath, openDriver, "cold", "known", "suffix"]),
  ]
  receipts.push(...await Promise.all(commands))
  const { readdirSync } = await import("node:fs")
  const traceIn = (base: string): Json[] => {
    const folder = readdirSync(base)[0]
    if (!folder) throw new Error(`missing probe output: ${base}`)
    return readFileSync(join(base, folder, "trace.jsonl"), "utf8").trim().split("\n").map((line) => JSON.parse(line))
  }
  const checking = (id: string, evaluateResult: () => boolean, evidence: string): void => {
    try { results.push({ id, result: evaluateResult() ? "PASS" : "FAIL", evidence }) }
    catch (error) { results.push({ id, result: "BLOCKED", evidence: `${evidence}: ${String(error)}` }) }
  }
  checking("G12", () => traceIn(join(bundle, "base-p4/runs")).some((row) => row.name === "interrupts-identical" && row.identical === true), "native double Escape identical across turn switch; Router atomic target guard separate")
  checking("G13", () => {
    const observed = traceIn(join(bundle, "base-p7/runs"))
    return observed.filter((row) => row.kind === "switch-window" && row.requests.some((path: string) => path.startsWith("POST /api/rpc/opencode.goal/get"))).length === 8 && observed.some((row) => row.kind === "plugin-call-arrived")
  }, "8 goal switch requests and actual plugin report")
  const nativeEnd = (scenario: string): Json | undefined => traceInFromExact(join(round5Root, "native/runs", `${scenario}-gate`)).find((row) => row.kind === "viewport-confirmed")?.samples[0]
  function traceInFromExact(folder: string): Json[] { return readFileSync(join(folder, "trace.jsonl"), "utf8").trim().split("\n").map((line) => JSON.parse(line)) }
  checking("G14/G20", () => Boolean(nativeEnd("one-phone-base")?.parked && nativeEnd("one-phone-owned")?.outcome === "tail-intent" && nativeEnd("one-phone-owned")?.parked === false && nativeEnd("one-fast-mousewidget")?.parked === false), "stock End negative control and owned key/click positive; staged local module is required for guard")
  const returnReceipts = readdirSync(join(dirname(openDriver), "native/runs")).map((name) => {
    try { return JSON.parse(readFileSync(join(dirname(openDriver), "native/runs", name, "receipt.json"), "utf8")) as Json } catch { return { name } }
  })
  checking("G23–G25", () => returnReceipts.length === 5 && returnReceipts.every((receipt) => receipt.exit === 0 || receipt.exit === "observed" || receipt.keptExactViewport !== undefined) && receipts.filter((receipt) => receipt.name.startsWith("native-offline") || receipt.name.startsWith("native-stale") || receipt.name.startsWith("native-reopen") || receipt.name === "native-cold").every((receipt) => receipt.code === 0), "native cold, preserved vs reread, stale permission and stale interrupt return cases")
  writeFileSync(join(bundle, "reopen-receipts.json"), JSON.stringify(returnReceipts, null, 2))
  return { receipts, results }
}

const run = await (tier === "data" ? dataTier() : nativeTier())
const elapsed = Math.round(performance.now() - start)
const report = { target: targetName, vendor, head, tier, stress, elapsed, originalLoad, finalLoad: loadavg(), ...run }
writeFileSync(join(bundle, "result.json"), JSON.stringify(report, null, 2))
const lintLine = run.results.map((result) => [result.id, result.result, result.evidence].join("\t"))
appendFileSync(join(bundle, "table.tsv"), ["guarantee\tresult\tevidence", ...lintLine, ""].join("\n"))
console.log(`${targetName} ${tier} ${elapsed} ms — ${join(bundle, "result.json")}`)
for (const result of lintLine) console.log(result)
if (run.results.some((result) => result.result !== "PASS")) process.exitCode = 1
