import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { Miniflare, convertV4MiniflareOptions } from "miniflare";
import { z } from "zod";

for (const role of ["central", "link"] as const) {
  test(`optimized production ${role} loads in workerd`, async (): Promise<void> => {
    const directory = role === "central" ? "build" : "build-link";
    const root = fileURLToPath(
      new URL(`../../crates/collaboration-central-cloudflare/${directory}/`, import.meta.url),
    );
    const wasm = join(root, "index_bg.wasm");
    const compiled = new WebAssembly.Module(readFileSync(wasm));
    for (const section of ["name", "producers"])
      assert.equal(
        WebAssembly.Module.customSections(compiled, section).length,
        0,
        `unstripped ${section}`,
      );
    const runtime = new Miniflare(
      convertV4MiniflareOptions({
        host: "127.0.0.1",
        port: 0,
        cf: false,
        workers: [
          {
            name: role,
            compatibilityDate: "2026-08-21",
            compatibilityFlags: ["webcrypto_modern_algorithms"],
            modulesRoot: root,
            modules: [
              { type: "ESModule", path: join(root, "index.js") },
              { type: "CompiledWasm", path: wasm },
            ],
            durableObjects:
              role === "central"
                ? {
                    CENTRAL: { className: "CentralObject", useSQLite: true },
                    WORKSPACE_STORE: { className: "WorkspaceStoreObject", useSQLite: true },
                    KEK_LEDGER: { className: "KekLedgerObject", useSQLite: true },
                  }
                : {},
            outboundService: (): never => {
              throw new Error("unexpected outbound request");
            },
          },
        ],
      }),
    );
    try {
      const { origin } = await runtime.ready;
      const unknown = await runtime.dispatchFetch(origin + "/unknown");
      assert.equal(unknown.status, 404);
      await unknown.text();
      if (role === "link") {
        const refused = await runtime.dispatchFetch(origin + "/internal/device-login-decisions");
        assert.equal(refused.status, 405);
        assert.equal(
          refused.headers.get("x-collaboration-central-entry"),
          "collaboration-central-link-entry",
        );
        await refused.text();
        return;
      }
      const namespace: unknown = await runtime.getDurableObjectNamespace("CENTRAL", role);
      assert.ok(
        typeof namespace === "object" &&
          namespace !== null &&
          "idFromName" in namespace &&
          typeof namespace.idFromName === "function" &&
          "get" in namespace &&
          typeof namespace.get === "function",
      );
      const organization = "019f0000-0000-7000-8000-000000000010";
      const stub: unknown = namespace.get(namespace.idFromName(organization));
      assert.ok(
        typeof stub === "object" &&
          stub !== null &&
          "fetch" in stub &&
          typeof stub.fetch === "function",
      );
      // The real object refuses a portal request without the private entry marker.
      const response: unknown = await stub.fetch("https://central.internal/internal/mcp-portal", {
        method: "POST",
        headers: {
          "x-central-object-address": JSON.stringify({ kind: "central", value: organization }),
        },
      });
      z.object({ status: z.literal(403) }).parse(response);
    } finally {
      await runtime.dispose();
    }
  });
}
