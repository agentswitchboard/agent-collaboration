import { spawnSync } from "node:child_process";
import { input, documents, labels, locationRanges, fetch } from "./lsif-index.ts";

function gitSearch(word: string) {
  const result = spawnSync("git", ["grep", "-n", "-w", word, "--", "*.rs"], { encoding: "utf8" });
  if (result.status !== 0) throw new Error(result.stderr || "Text search did not match " + word);
  return result.stdout.trimEnd().split("\n");
}
function observe(file: string, line: number, name: string) {
  return { file, line, name, results: locationRanges(file, line, name).map(fetch) };
}
const checks = {
  pending: [29, 39, 58].map(line => observe("crates/codex-router-host/src/auth_file_reload.rs", line, "pending")),
  uniqueMethods: [
    ["crates/codex-router-host/src/session_owner_calls.rs", 249, "settlement_requested"],
    ["crates/acp-client-runtime/src/acp_transport/restore_registration.rs", 17, "select_restore_registration"],
    ["crates/codex-router-host/src/auth_file_reload/native_file_events.rs", 120, "rearm_auth_inode"],
  ].map(([file, line, name]) => ({
    ...observe(String(file), Number(line), String(name)),
    textSearch: gitSearch(String(name)),
  })),
  trait: {
    definition: observe("crates/codex-router-host/src/external_provider_supervisor/harness_connection.rs", 18, "session_provider"),
    call: observe("crates/codex-router-host/src/external_provider_supervisor.rs", 420, "session_provider"),
  },
};
console.log(JSON.stringify({ input, labels: Object.fromEntries(labels), documents: documents.size, checks }, null, 2));
