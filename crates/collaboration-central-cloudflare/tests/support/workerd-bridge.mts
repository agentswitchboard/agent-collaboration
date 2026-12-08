// Starts the established loader. Requests and business assertions belong to Rust.
import { createInterface } from "node:readline";
import type { Writable } from "node:stream";
import { access, readFile } from "node:fs/promises";
import { join } from "node:path";
import {
  WorkerdStorage,
  C2EvictionError,
  centralTestBundle,
  centralLinkTestBundle,
  workerdSignInPlanSchema,
  workerdBridgeCommandSchema,
  workerdBridgeObservationSchema,
  workerdClockAcknowledgementSchema,
  workerdLauncherTimeSchema,
} from "../../../../verification/targets/workerd-storage.ts";
import { constructMiniflareWithOwnedSignalShutdown } from "../../../../verification/test-support/miniflare-signal-shutdown.ts";
import { C2WitnessRecorder } from "../../../../verification/observations/central/c2-witness.ts";
import {
  StatementCrashCutBarrier,
  WorkerdSpawnCapture,
} from "../../../../verification/targets/workerd-statement-crash-cut.ts";
const arguments_ = process.argv.slice(2);
const witnessIndex = arguments_.indexOf("--c2-witness");
const witness = witnessIndex === -1 ? undefined : new C2WitnessRecorder();
const ordinaryProbeValue = process.env.CODEX_ROUTER_C2_ORDINARY_ACCEPT_PROBE;
if (ordinaryProbeValue !== undefined && ordinaryProbeValue !== "1")
  throw new Error("invalid ordinary accept probe selection");
const ordinaryProbe = ordinaryProbeValue === "1";
if (ordinaryProbe && witness === undefined)
  throw new Error("ordinary probe requires C2 witness opt-in");
if (witnessIndex !== -1) arguments_.splice(witnessIndex, 1);
let milliseconds: number | undefined;
const launcherIndex = arguments_.indexOf("--launcher-time-ms");
if (launcherIndex !== -1) {
  const initialTime = arguments_[launcherIndex + 1];
  const parsed = workerdLauncherTimeSchema.safeParse(Number(initialTime));
  if (initialTime === undefined || !/^(0|[1-9]\d*)$/.test(initialTime) || !parsed.success)
    throw new Error("launcher time must be a supported integer millisecond");
  milliseconds = parsed.data;
  arguments_.splice(launcherIndex, 2);
}
if (witness !== undefined && milliseconds === undefined)
  throw new Error("C2 witness requires an injected launcher clock");
const persistenceIndex = arguments_.indexOf("--persistence-directory");
const persistenceDirectory = persistenceIndex === -1 ? undefined : arguments_[persistenceIndex + 1];
if (persistenceIndex !== -1) {
  if (persistenceDirectory === undefined) throw new Error("persistence directory is required");
  arguments_.splice(persistenceIndex, 2);
}
// Negative control only: start the central bundle without WebCrypto ML-DSA.
const flagOffIndex = arguments_.indexOf("--without-webcrypto-modern-algorithms");
const withoutModernWebCrypto = flagOffIndex !== -1;
if (withoutModernWebCrypto) arguments_.splice(flagOffIndex, 1);
const [option, planPath] = arguments_;
if (
  arguments_.length !== 0 &&
  (arguments_.length !== 2 || option !== "--signin-plan" || planPath === undefined)
)
  throw new Error(
    "usage: workerd-bridge.mts [--signin-plan <fixture-plan.json>] [--launcher-time-ms <milliseconds>] [--c2-witness] [--without-webcrypto-modern-algorithms]",
  );
const plan =
  planPath === undefined
    ? undefined
    : workerdSignInPlanSchema.parse(JSON.parse(await readFile(planPath, "utf8")));
const bundle = centralTestBundle();
const linkBundle = plan === undefined ? undefined : centralLinkTestBundle();
for (const selected of linkBundle === undefined ? [bundle] : [bundle, linkBundle]) {
  for (const name of ["index.js", "index_bg.wasm"]) {
    const path = join(selected.bundleDirectory, name);
    try {
      await access(path);
    } catch {
      process.stderr.write(`WORKERD_BUNDLE_MISSING ${JSON.stringify({ path })}\n`);
      process.exit(1);
    }
  }
}
const organizations = new Set<string>();
const crashCut = plan?.approvalCrashCut === true ? new StatementCrashCutBarrier() : undefined;
const spawnCapture = crashCut === undefined ? undefined : new WorkerdSpawnCapture();
const host = await WorkerdStorage.start(
  {
    ...bundle,
    textBindings: { ...bundle.textBindings, ...plan?.textBindings },
    durableObjects: { ...bundle.durableObjects, CENTRAL: "CentralObject" },
    ...(withoutModernWebCrypto ? { compatibilityFlags: [] } : {}),
    ...(witness === undefined ? {} : { c2Witness: witness }),
    ...(ordinaryProbe ? { c2OrdinaryAcceptProbe: true } : {}),
    ...(crashCut === undefined ? {} : { approvalCrashCut: crashCut.handler }),
  },
  plan === undefined || linkBundle === undefined
    ? undefined
    : {
        linkBundle: {
          ...linkBundle,
          textBindings: { ...bundle.textBindings, ...plan.textBindings },
        },
        jwks: {
          ...(plan.jwksFixtureUrl === undefined ? {} : { fixtureUrl: plan.jwksFixtureUrl }),
          ...(plan.publicTrapJwks === undefined ? {} : { publicTrapJwks: plan.publicTrapJwks }),
        },
      },
  milliseconds === undefined
    ? undefined
    : Object.assign(
        (organization: string): number => {
          organizations.add(organization);
          return workerdLauncherTimeSchema.parse(milliseconds);
        },
        // The front door reads the same cell without making an organization live.
        { now: (): number => workerdLauncherTimeSchema.parse(milliseconds) },
      ),
  {
    createRuntime: constructMiniflareWithOwnedSignalShutdown,
    ...(persistenceDirectory === undefined ? {} : { persistenceDirectory }),
  },
).finally(() => spawnCapture?.stop());
const workerd = spawnCapture?.workerd();

/** Disposes the host; after a crash cut killed workerd, its lost runtime is expected. */
async function closeHost(): Promise<void> {
  crashCut?.release();
  if (workerd?.exited() === true) {
    await host.close().catch(() => undefined);
    return;
  }
  await host.close();
}

async function control(
  organization: string,
  operation: "clock" | "raw-signin-observe",
  body: unknown,
): Promise<unknown> {
  const prefix = plan === undefined ? "" : "/public";
  return host.dispatchJson(`${prefix}/test-support/workspace/${organization}/${operation}`, body);
}

async function answer(line: string): Promise<unknown> {
  let input: unknown;
  try {
    input = JSON.parse(line);
  } catch {
    return { answer: "refused", error: "invalid bridge command" };
  }
  const parsed = workerdBridgeCommandSchema.safeParse(input);
  if (!parsed.success) return { answer: "refused", error: "invalid bridge command" };
  if ("crashCutContinue" in parsed.data) {
    if (crashCut === undefined) return { answer: "refused", error: "crash cut not enabled" };
    return { answer: "crashCutContinued", held: crashCut.continueHeld() };
  }
  if ("jwksRequests" in parsed.data && plan !== undefined)
    return { answer: "jwksRequests", ...host.observeJwksRequests() };
  if ("jwksRequests" in parsed.data || milliseconds === undefined)
    return { answer: "refused", error: "invalid bridge command" };
  try {
    if ("c2Evict" in parsed.data) {
      if (witness === undefined) return { answer: "refused", error: "C2 witness not enabled" };
      try {
        await host.evictCentral(parsed.data.c2Evict);
      } catch (error: unknown) {
        if (ordinaryProbe)
          process.stderr.write(
            `C2_ORDINARY_ACCEPT_PROBE ${JSON.stringify({
              stage: "eviction",
              disposition:
                error instanceof C2EvictionError && error.reason === "activeReferences"
                  ? "active-references"
                  : "unclassified-eviction-failure",
              events: witness.snapshot(),
            })}\n`,
          );
        return {
          answer: "c2EvictionFailed",
          reason: error instanceof C2EvictionError ? error.reason : "platformFailure",
        };
      }
      return { answer: "c2Evicted", organization: parsed.data.c2Evict };
    }
    if ("c2Witness" in parsed.data) {
      if (witness === undefined) return { answer: "refused", error: "C2 witness not enabled" };
      witness.phase = parsed.data.c2Witness.phase;
      const diagnostic = parsed.data.c2Witness.holdDecidingDiagnostic;
      if (diagnostic !== undefined) witness.holdDecidingDiagnostic(diagnostic);
      const upgrades = parsed.data.c2Witness.waitForUpgrades;
      const events =
        upgrades === undefined
          ? witness.snapshot()
          : await witness.settledLifecycle("upgrade", upgrades);
      return { answer: "c2Witness", events };
    }
    if ("c2SettleAlarms" in parsed.data) {
      if (witness === undefined) return { answer: "refused", error: "C2 witness not enabled" };
      const { phase, correlationIds, expectRefused } = parsed.data.c2SettleAlarms;
      return {
        answer: "c2Witness",
        events: await witness.settledAlarms(phase, correlationIds, expectRefused),
      };
    }
    if ("setExternalTimeMs" in parsed.data) {
      if (witness === undefined) return { answer: "refused", error: "C2 witness not enabled" };
      milliseconds = parsed.data.setExternalTimeMs;
      return { answer: "externalTimeSet", setTimeMs: milliseconds };
    }
    if ("setTimeMs" in parsed.data) {
      milliseconds = parsed.data.setTimeMs;
      const live = [...organizations];
      try {
        for (const organization of live) {
          workerdClockAcknowledgementSchema.parse(
            await control(organization, "clock", milliseconds),
          );
        }
      } catch {
        // An uncertain push invalidates this fixture run; never retry or pretend rollback.
        return { answer: "failed", error: "bridge time may be partly applied" };
      }
      return { answer: "timeSet", setTimeMs: milliseconds, liveFleets: live.length };
    }
    const organization = parsed.data.observe;
    const observation = workerdBridgeObservationSchema.parse(
      organizations.has(organization)
        ? await control(organization, "raw-signin-observe", {})
        : JSON.parse(
            await readFile(
              new URL(
                "../../../collaboration-central-core/src/signin_observation_empty.json",
                import.meta.url,
              ),
              "utf8",
            ),
          ),
    );
    return { answer: "observed", organization, observation };
  } catch {
    // Never serialize a failed request, compact statement or raw response here.
    return { answer: "failed", error: "bridge control failed" };
  }
}

async function writeAnswer(output: Writable, answer: unknown): Promise<void> {
  await new Promise<void>((resolve, reject) => {
    output.once("error", reject);
    output.write(`${JSON.stringify(answer)}\n`, (error) => {
      if (error !== null && error !== undefined) reject(error);
      else {
        output.off("error", reject);
        resolve();
      }
    });
  });
}

async function runCommands(): Promise<void> {
  await writeAnswer(process.stdout, { origin: host.origin });
  const commands = createInterface({ input: process.stdin, terminal: false });
  for await (const command of commands) {
    if (command === "close") {
      commands.close();
      break;
    }
    if (command.trim() !== "") await writeAnswer(process.stderr, await answer(command));
  }
}

try {
  await runCommands();
} catch (error: unknown) {
  try {
    await closeHost();
  } catch (cleanup: unknown) {
    throw new AggregateError([error, cleanup], "Bridge command and cleanup failed", {
      cause: error,
    });
  }
  throw error;
}
await closeHost();
