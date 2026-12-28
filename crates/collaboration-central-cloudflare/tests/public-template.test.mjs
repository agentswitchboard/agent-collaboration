import { readFileSync } from "node:fs";
import { checkDeployTemplate } from "../../../verification/tooling/check-central-worker-bundle.ts";
import test from "node:test";
import assert from "node:assert/strict";
import template from "../cloudflare.config.ts";
import linkTemplate from "../cloudflare-link.config.ts";

const tooling = readFileSync(new URL("../wrangler.config.ts", import.meta.url), "utf8");
for (const [file, { worker }] of [
  ["cloudflare.config.ts", template],
  ["cloudflare-link.config.ts", linkTemplate],
]) {
  test(file + " persists Worker logs without invocation headers or private configuration", () => {
    const source = readFileSync(new URL("../" + file, import.meta.url), "utf8");
    assert.deepEqual(worker.observability, {
      enabled: true,
      redactQueryString: true,
      logs: { enabled: true, headSamplingRate: 1, invocationLogs: false, persist: true },
    });
    for (const key of ["accountId", "domains", "routes", "secrets"]) {
      assert.equal(Object.hasOwn(worker, key), false);
    }
    assert.match(worker.name, /^replace-[a-z-]+$/);
    assert.deepEqual(
      Object.keys(worker.env).sort(),
      worker === template.worker
        ? ["CENTRAL", "KEK_LEDGER", "SIGN_IN_KEYS", "WORKSPACE_STORE"]
        : ["CENTRAL", "KEK_LEDGER"],
    );
    for (const binding of Object.values(worker.env)) {
      assert.deepEqual(Object.keys(binding).sort(), ["exportName", "type", "worker"]);
      assert.match(binding.worker, /^replace-[a-z-]+$/);
      assert.match(binding.type, /^(durable-object|worker)$/);
    }
    assert.match(worker.entrypoint, /^build(-link)?\/index\.js$/);
    assert.doesNotMatch(
      JSON.stringify(worker).replace(worker.entrypoint, ""),
      /@|[a-z0-9-]+\.[a-z]{2,}|[a-f0-9]{32}|secret/i,
    );
    assert.equal(checkDeployTemplate(source, tooling), undefined);
    for (const invalid of [
      source.replace(/observability: \{[\s\S]*?\n    \},/, ""),
      source.replace("enabled: true", "enabled: false"),
      source.replace(/(logs:\s*\{\s*enabled:) true/, "$1 false"),
      source.replace("headSamplingRate: 1", "headSamplingRate: 0.1"),
      source.replace("invocationLogs: false", "invocationLogs: true"),
      source.replace("persist: true", "persist: false"),
      source.replace("redactQueryString: true,", ""),
      source.replace("logs:", "traces: { enabled: true }, logs:"),
    ]) {
      assert.equal(
        checkDeployTemplate(invalid, tooling),
        "Worker deploy template must enable persisted observability logs with query-string redaction and invocationLogs disabled",
      );
    }
  });
}

test("the public deployment template binds each workspace store to its SQLite object class", () => {
  assert.deepEqual(template.worker.env.WORKSPACE_STORE, {
    type: "durable-object",
    worker: "replace-worker-name",
    exportName: "WorkspaceStoreObject",
  });
  assert.deepEqual(template.worker.exports.WorkspaceStoreObject, {
    type: "durable-object",
    storage: "sqlite",
  });
});

test("the storage template enables WebCrypto ML-DSA for ticket-key custody", () => {
  assert.deepEqual(template.worker.compatibilityFlags, ["webcrypto_modern_algorithms"]);
});

test("the public deployment template binds the separate-restore-domain KEK ledger object", () => {
  assert.deepEqual(template.worker.env.KEK_LEDGER, {
    type: "durable-object",
    worker: "replace-worker-name",
    exportName: "KekLedgerObject",
  });
  assert.deepEqual(linkTemplate.worker.env.KEK_LEDGER, {
    type: "durable-object",
    worker: "replace-central-worker-name",
    exportName: "KekLedgerObject",
  });
  assert.deepEqual(template.worker.exports.KekLedgerObject, {
    type: "durable-object",
    storage: "sqlite",
  });
});

test("only the storage template binds the named Sign-in keys entrypoint", () => {
  assert.deepEqual(template.worker.env.SIGN_IN_KEYS, {
    type: "worker",
    worker: "replace-sign-in-worker-name",
    exportName: "SignInJwks",
  });
  assert.equal(Object.hasOwn(linkTemplate.worker.env, "SIGN_IN_KEYS"), false);
});
