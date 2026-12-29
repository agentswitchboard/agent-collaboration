import { join } from "node:path";
import { signedBinary } from "./preview-build.ts";
import { descendantsOf, stopRecorded, connectionsTo, livingRecords } from "./preview-down.ts";
import { PreviewRun, startMac } from "./preview-stack.ts";
import type { MacName, ReadyState } from "./preview-schemas.ts";

export async function restartMac(state: ReadyState, name: MacName): Promise<string> {
  const { addresses, stateDirectory, processes, binaries } = state;
  const mac = addresses.macs.find((one) => one.name === name);
  const label = name === "mac-a" ? "Preview Mac A" : "Preview Mac B";
  const host = processes.find((record) => record.role === label);
  if (
    !mac ||
    mac.label !== label ||
    !host ||
    host.command !== binaries.previewRouterHost.path ||
    !host.command.endsWith("/preview-router-host")
  )
    throw new Error("missing recorded preview Host for " + label);
  for (const binary of [binaries.previewRouterHost, binaries.codexRouter]) {
    if (signedBinary(binary.path).sha512 !== binary.sha512)
      throw new Error("preview build changed since startup");
  }
  const children = processes.filter((record) => record.role === "child of " + label);
  const descendants = descendantsOf([host]);
  if ((await stopRecorded(host)) !== "stopped")
    throw new Error("could not stop the recorded " + label);
  for (const child of descendants) {
    if ((await stopRecorded(child)) === "running")
      throw new Error("child still running for " + label);
  }
  if (livingRecords(children).length)
    throw new Error("a recorded child is still running for " + label);
  const run = new PreviewRun({
    ...state,
    processes: processes.filter((record) => record !== host && !children.includes(record)),
  });
  const replacement = await startMac({
    run,
    plan: { ...mac, appServerSocket: join(stateDirectory, name + "-app", "app.sock") },
    signInOrigin: addresses.signInOrigin,
    centralLinkOrigin: addresses.centralLinkOrigin,
    organizationId: addresses.organizationId,
  });
  if (
    replacement.machineId !== mac.machineId ||
    replacement.proxyPort !== mac.proxyPort ||
    replacement.mcpPort !== mac.mcpPort
  )
    throw new Error("resumed Mac identity or ports changed");
  const started = run.state.processes.find((record) => record.role === label);
  if (!started) throw new Error("missing resumed Host");
  for (const child of descendantsOf([started])) run.record(child);
  const inspectedProcesses = livingRecords(run.state.processes).map((record) => record.pid);
  const connectionsToProduction = connectionsTo(19742, inspectedProcesses);
  const [first, second] = addresses.macs;
  run.finish(
    { ...addresses, macs: first === mac ? [replacement, second] : [first, replacement] },
    { ...state.isolation, inspectedProcesses, connectionsToProduction },
  );
  if (connectionsToProduction.length) throw new Error("preview connected to port 19742");
  return `restarted ${label} (pid ${started.pid})`;
}
