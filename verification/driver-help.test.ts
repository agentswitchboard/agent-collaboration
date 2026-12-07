import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

// Leave Node's module loader in place and reject application I/O before the entry point runs.
const forbidFileAccess = `data:text/javascript,${encodeURIComponent(`
  import fs from "node:fs";
  import { registerHooks, syncBuiltinESMExports } from "node:module";
  let loadingModule = false;
  registerHooks({
    load(url, context, nextLoad) {
      loadingModule = true;
      try {
        return nextLoad(url, context);
      } finally {
        loadingModule = false;
      }
    },
  });
  for (const operation of [
    "readFile", "writeFile", "appendFile", "access", "open", "stat", "mkdir", "exists",
  ]) {
    for (const [api, name] of [[fs, operation], [fs, operation + "Sync"], [fs.promises, operation]]) {
      const call = api[name];
      if (!call) continue;
      api[name] = (...args) => {
        if (loadingModule) return call(...args);
        process.stderr.write("unexpected file access: " + name + "\\n");
        throw new Error(name);
      };
    }
  }
  syncBuiltinESMExports();
`)}`;

const drivers = [
  ["./observations/mcp-control/run.ts", /usage: .*run\.ts PLAN\.json \[--check\]/u],
  ["./observations/providers/mcp/mcp-live-record.ts", /usage: .*mcp-live-record\.ts <plan\.json>/u],
  [
    "../scripts/verification/tui/terminal/terminal-qualification.ts",
    /usage: .*terminal-qualification\.ts OUTPUT\.json/u,
  ],
] as const;

for (const [driver, usage] of drivers) {
  for (const flag of ["--help", "-h"]) {
    test(`${driver} ${flag} prints usage before touching files`, () => {
      const entry = fileURLToPath(new URL(driver, import.meta.url));
      const result = spawnSync(process.execPath, ["--import", forbidFileAccess, entry, flag], {
        encoding: "utf8",
      });

      assert.ifError(result.error);
      assert.equal(result.status, 0, result.stderr);
      assert.equal(result.stderr, "");
      assert.match(result.stdout, usage);
    });
  }
}
