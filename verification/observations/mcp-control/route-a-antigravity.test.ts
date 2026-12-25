// What a Route A plan may declare for Antigravity, and what the debug Host is then started with.
// Nothing here starts a Host or an agent; antigravity-launcher.test.ts runs the launcher itself.
import assert from "node:assert/strict";
import {
  chmodSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  realpathSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";
import { after, test } from "node:test";
import { concurrentSteerAgentProblem } from "./admission/concurrent-steer-agent-declaration.ts";
import type { ControlPlan } from "./admission/control-plan.ts";
import { prepareProvider, routePlanSchema } from "./route-a.ts";
import {
  antigravityHostArguments,
  antigravityJourneyProblem,
  antigravityPromptBudget,
  antigravitySelection,
  checkAntigravityLaunch,
} from "./route-a-antigravity.ts";
import { withScriptedHosts, SELECTION } from "./test-support/concurrent-steer-stand-in.ts";
import { createArguments } from "./transport/journey-requests.ts";

const root = realpathSync(mkdtempSync(join(tmpdir(), "route-a-antigravity-")));
after(() => rmSync(root, { recursive: true, force: true }));
const profileHome = join(root, "profile");
mkdirSync(profileHome, { mode: 0o700 });
const antigravity = { executable: process.execPath, profileHome, selection: SELECTION };
const cursor = {
  executable: process.execPath,
  selection: { model: "grok-4.7", advertisedLabel: "Grok 4.7" },
};
const routePlan = (changes: Readonly<Record<string, unknown>>): Record<string, unknown> => ({
  repository: "/repository",
  sourceHead: "a".repeat(40),
  proxyBaseline: "b".repeat(40),
  buildManifest: "/manifest.json",
  evidence: "/evidence",
  runDirectory: join(root, "run"),
  version: "0.0.0",
  antigravity,
  deadline: "2099-01-01T00:00:00Z",
  journey: { kind: "settingsReloadSeed" },
  ...changes,
});

test("an Antigravity plan names its profile home and runs in auto mode", () => {
  const plan = routePlanSchema.parse(routePlan({}));
  assert.equal(plan.antigravity?.mode, "auto");
  assert.equal(prepareProvider(plan).kind, "antigravity");
});
for (const [label, changed, reason] of [
  [
    "the effort the agent resets to",
    { selection: { ...SELECTION, effort: "high" } },
    /proves nothing/,
  ],
  ["no effort", { selection: { model: SELECTION.model } }, /effort/],
  ["another vendor's model", { selection: { ...SELECTION, model: "haiku" } }, /Antigravity model/],
  ["no profile home", { profileHome: undefined }, /profileHome/],
  ["arguments, which the Router now builds", { arguments: ["acp"] }, /[Uu]nrecognized key/],
] as const)
  test(`an Antigravity plan refuses ${label}`, () => {
    const result = routePlanSchema.safeParse(
      routePlan({ antigravity: { ...antigravity, ...changed } }),
    );
    assert.match(String(result.error), reason);
  });

for (const [label, changes, reason] of [
  ["two providers", { cursor }, /declare one provider/],
  [
    "a live Cursor run, which would load the owner's settings",
    { antigravity: undefined, cursor, journey: { kind: "preflight" } },
    /live Cursor runs are refused/,
  ],
  ["Cursor for an Antigravity journey", { antigravity: undefined, cursor }, /for Antigravity/],
  ["Claude for an Antigravity journey", { antigravity: undefined }, /for Antigravity/],
  ["Antigravity for a Claude journey", { journey: { kind: "liveSteer" } }, /not Antigravity/],
] as const)
  test(`Route A refuses ${label} before it starts anything`, () => {
    const plan = routePlanSchema.parse(routePlan(changes));
    assert.throws(() => prepareProvider(plan), reason);
  });

test("Claude may run the settings reload once its effort is declared, and nothing else here", () => {
  for (const journey of ["settingsReloadSeed", "settingsReloadReopen"]) {
    assert.equal(antigravityJourneyProblem(journey, false, true), null);
    assert.match(String(antigravityJourneyProblem(journey, false, false)), /for Antigravity/);
  }
  assert.match(
    String(antigravityJourneyProblem("concurrentSteer", false, true)),
    /for Antigravity/,
  );
});

const launch = (runDirectory: string, reopen: boolean, changes: object = {}) =>
  checkAntigravityLaunch(
    { ...antigravity, mode: "auto", ...changes },
    runDirectory,
    "/gate.ts",
    reopen,
  );

test("the Host gets a private launcher and the profile home, and no agent arguments", () => {
  const runDirectory = join(root, "fresh");
  const checked = launch(runDirectory, false);
  assert.throws(() => statSync(checked.launcher), /ENOENT/, "a check alone writes nothing");
  assert.deepEqual(antigravityHostArguments(checked, "/first-capture"), [
    "--antigravity-acp-executable",
    checked.launcher,
    "--antigravity-profile-home",
    profileHome,
  ]);
  assert.equal(statSync(checked.launcher).mode & 0o777, 0o700);
  assert.deepEqual(readdirSync(checked.hostHome), [".gemini"], "the Host's home holds no settings");
  assert.deepEqual(readdirSync(join(checked.hostHome, ".gemini")), []);
  assert.throws(() => launch(runDirectory, false), /another run's Antigravity launcher/);
});

test("a reopened Host gets the same launcher and profile, and writes a new capture", () => {
  const runDirectory = join(root, "reopened");
  assert.throws(() => launch(runDirectory, true), /seed's own Antigravity launcher/);
  const seed = launch(runDirectory, false);
  const seeded = antigravityHostArguments(seed, "/first-capture");
  const bytes = readFileSync(seed.launcher, "utf8");
  assert.throws(
    () => launch(runDirectory, true, { executable: "/bin/sh" }),
    /seed's own Antigravity launcher/,
  );
  const reopened = launch(runDirectory, true);
  assert.deepEqual(antigravityHostArguments(reopened, "/second-capture"), seeded);
  assert.equal(readFileSync(seed.launcher, "utf8"), bytes);
  assert.equal(readFileSync(seed.captureFile, "utf8"), "/second-capture");
});

test("a profile home the debug Host would refuse stops the check", () => {
  const open = join(root, "open");
  mkdirSync(open);
  chmodSync(open, 0o755);
  const linked = join(root, "linked");
  symlinkSync(profileHome, linked);
  const file = join(root, "file");
  writeFileSync(file, "");
  for (const wrong of [open, linked, file, join(root, "missing")])
    assert.throws(
      () => launch(join(root, "refused"), false, { profileHome: wrong }),
      /canonical owner-private directory/,
    );
  for (const wrong of [join(homedir(), ".codex-router", "profile"), join(root, "refused", "home")])
    assert.throws(
      () => launch(join(root, "refused"), false, { profileHome: wrong }),
      /inside a Router or run directory/,
    );
});

test("only a scripted agent is recorded as scripted", () => {
  const scripted = new URL("./test-support/scripted-antigravity.ts", import.meta.url).pathname;
  const kind = (executable: string): string =>
    launch(join(root, "kind"), false, { executable }).agentKind;
  assert.deepEqual([kind(process.execPath), kind(scripted)], ["native", "scripted"]);
});

test("the debug Host declares both flags this launch passes, and no arguments flag", () => {
  const source = readFileSync(
    new URL(
      "../../../crates/codex-router-debug-hosts/src/bin/authenticated_provider_debug_host/launch_options.rs",
      import.meta.url,
    ),
    "utf8",
  );
  assert.match(source, /^ {4}antigravity_acp_executable: Option<PathBuf>,$/m);
  assert.match(source, /^ {4}antigravity_profile_home: ?Option<PathBuf>,$/m);
  assert.doesNotMatch(source, /antigravity_acp_arguments/);
});

test("the whole set allows six prompts, one of them only if an idle steer is wrongly run", () => {
  const journeys = [
    "settingsReloadSeed",
    "settingsReloadReopen",
    "concurrentSteer",
    "idleSteer",
    "routerMcpReach",
  ];
  assert.equal(
    journeys.reduce((total, journey) => total + antigravityPromptBudget(journey), 0),
    6,
  );
});

test("a control plan must declare what each Antigravity journey relies on", async () => {
  await withScriptedHosts("none", async (start) => {
    const { plan } = await start("seed", "settingsReload");
    assert.equal(concurrentSteerAgentProblem(plan), null);
    const select = (changes: object): ControlPlan => ({
      ...plan,
      peer: {
        kind: "provider",
        selection: { ...antigravitySelection({ ...antigravity, mode: "auto" }), ...changes },
      },
    });
    const { sessionControl } = plan;
    if (sessionControl === undefined) throw new Error("no session control");
    for (const [wrong, reason] of [
      [{ ...plan, endpointId: "cursor-local" }, /real Antigravity endpoint/],
      [select({ effort: undefined }), /a model and an effort/],
      [select({ selectOnRestore: false }), /a model and an effort/],
      [select({ effort: "high" }), /returns to high effort/],
      [{ ...plan, sessionControl: { ...sessionControl, restore: "resume" } }, /restores by load/],
    ] as const)
      assert.match(concurrentSteerAgentProblem(wrong as ControlPlan) ?? "accepted", reason);
  });
});

test("create sends the declared effort beside the model, and neither when the launch pins them", async () => {
  await withScriptedHosts("none", async (start) => {
    const { plan } = await start("single", "idleSteer");
    const sent = createArguments(plan, "operation", 60);
    assert.deepEqual([sent["model"], sent["effort"]], [SELECTION.model, SELECTION.effort]);
    const pinned = createArguments(
      {
        ...plan,
        peer: {
          kind: "provider",
          selection: {
            ...antigravitySelection({ ...antigravity, mode: "auto" }),
            selectOnCreate: false,
          },
        },
      },
      "operation",
      60,
    );
    assert.equal("model" in pinned || "effort" in pinned, false);
  });
});
