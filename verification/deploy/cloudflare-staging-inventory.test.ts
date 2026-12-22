import assert from "node:assert/strict";
import { once } from "node:events";
import { createServer } from "node:http";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { command } from "../machines/owned-process.ts";
import {
  IncompleteListingError,
  type IncompleteListingReason,
} from "./cloudflare-listing-guard.ts";
import {
  createCloudflareApiClient,
  executeGuardedStagingMutation,
  listCloudflareStagingInventory,
  type CloudflareApiClient,
  type CloudflareStagingInventory,
} from "./cloudflare-staging-inventory.ts";

const token = "private-fixture-token";
const account = { id: "0000000000000000000000000000cafe", name: "private-approved" };
const policy = {
  approvedAccountId: account.id,
  approvedAccountName: account.name,
  productPin: "fixture-pin",
  workerName: "test/name",
  perPage: 1,
  neverTouchNames: ["private-protected"],
  candidateNames: ["new-worker"],
};
const prefix = `/client/v4/accounts/${account.id}/`;
const accountsPath = "/client/v4/accounts";
const endpoints = [
  "workers/scripts",
  "d1/database",
  "storage/kv/namespaces",
  "workers/durable_objects/namespaces",
  "workers/scripts/test%2Fname/versions",
  "workers/scripts/test%2Fname/deployments",
];
function replyFor(path: string, page: number): unknown {
  if (path === accountsPath)
    return {
      success: true,
      result: [account],
      result_info: { page, total_count: 1, total_pages: 1 },
    };
  const records: Record<string, unknown> = {
    "workers/scripts": { id: `worker-${page}`, unused: token },
    "d1/database": { uuid: `db-${page}`, name: `database-${page}` },
    "storage/kv/namespaces": { id: `kv-${3 - page}`, title: `cache-${3 - page}` },
    "workers/durable_objects/namespaces": {
      id: `do-${page}`,
      name: page === 1 ? "worker-1" : "object-2",
    },
    "workers/scripts/test%2Fname/versions": { id: `version-${page}` },
    "workers/scripts/test%2Fname/deployments": {
      id: `deployment-${page}`,
      versions: [{ version_id: `version-${page}`, percentage: 100 }],
    },
  };
  return {
    success: true,
    result: [records[path.slice(prefix.length)]],
    result_info: { page, count: 1, total_count: 2, total_pages: 2 },
  };
}
interface Fixture {
  readonly client: CloudflareApiClient;
  readonly requests: URL[];
  readonly baseUrl: string;
}
type ResponseOverride = (path: string, page: number) => unknown;
async function withApi(
  run: (api: Fixture) => Promise<void>,
  override?: ResponseOverride,
): Promise<void> {
  const requests: URL[] = [];
  const server = createServer((req, res): void => {
    const url = new URL(req.url ?? "/", "http://127.0.0.1");
    requests.push(url);
    if (
      req.headers.authorization !== `Bearer ${token}` ||
      req.headers.accept !== "application/json"
    ) {
      res.writeHead(403).end();
      return;
    }
    const page = Number(url.searchParams.get("page"));
    const response = override?.(url.pathname, page) ?? replyFor(url.pathname, page);
    if (response === "disconnect") req.socket.destroy();
    else if (response === "httpError") res.writeHead(500).end(token);
    else if (response === "notJson") res.end(token);
    else res.end(JSON.stringify(response));
  });
  try {
    server.listen(0, "127.0.0.1");
    await once(server, "listening");
    const address = server.address();
    assert.ok(address && typeof address !== "string");
    const baseUrl = `http://127.0.0.1:${address.port}/client/v4`;
    await run({ client: createCloudflareApiClient({ token, baseUrl }), requests, baseUrl });
  } finally {
    await server[Symbol.asyncDispose]();
  }
}
function assertSanitized(text: string): void {
  for (const sensitive of [token, account.id, "private-", "127.0.0.1"])
    assert.ok(!text.includes(sensitive));
}
function refused(reason: IncompleteListingReason): (error: unknown) => boolean {
  return (error: unknown): boolean => {
    assert.ok(error instanceof IncompleteListingError);
    assert.equal(error.reason, reason);
    assertSanitized(error.message + JSON.stringify(error));
    return true;
  };
}
test("all six multi-page listings contribute to the guarded inventory exactly once", async (): Promise<void> => {
  await withApi(async ({ client, requests }): Promise<void> => {
    let calls = 0;
    const inventory = await executeGuardedStagingMutation(client, {
      ...policy,
      pinnedVersionId: "version-1",
      onMutate: async (snapshot): Promise<CloudflareStagingInventory> => {
        calls++;
        return snapshot;
      },
    });
    assert.equal(calls, 1);
    assert.equal(inventory.complete, true);
    assert.equal(inventory.accountVerified, true);
    assert.equal(inventory.productPin, policy.productPin);
    assert.equal(inventory.pinnedVersionHealthy, true);
    assert.deepEqual(inventory.versions, [{ id: "version-1" }, { id: "version-2" }]);
    assert.deepEqual(inventory.activeWeights, [{ version_id: "version-1", percentage: 100 }]);
    assert.deepEqual(inventory.existingNames, [
      "cache-1",
      "cache-2",
      "database-1",
      "database-2",
      "object-2",
      "worker-1",
      "worker-2",
    ]);
    assert.deepEqual(inventory.rawNamespaces, [
      { id: "do-1", name: "worker-1" },
      { id: "do-2", name: "object-2" },
      { id: "kv-1", title: "cache-1" },
      { id: "kv-2", title: "cache-2" },
      { uuid: "db-1", name: "database-1" },
      { uuid: "db-2", name: "database-2" },
    ]);
    assertSanitized(JSON.stringify(inventory));
    assert.equal(requests[0]?.pathname, accountsPath);
    assert.equal(requests.length, 13);
    for (const endpoint of endpoints)
      assert.deepEqual(
        requests
          .filter((url): boolean => url.pathname === prefix + endpoint)
          .map((url): string | null => url.searchParams.get("page")),
        ["1", "2"],
      );
    assert.ok(requests.every((url): boolean => url.searchParams.get("per_page") === "1"));
    const { inventory: stale } = await listCloudflareStagingInventory(client, {
      ...policy,
      pinnedVersionId: "version-2",
    });
    assert.equal(stale.pinnedVersionHealthy, false);
  });
});
async function rejectMutation(
  api: Fixture,
  reason: IncompleteListingReason,
  candidate: string = "new-worker",
  maxPages: number = 5,
): Promise<void> {
  let mutated = false;
  await assert.rejects(
    executeGuardedStagingMutation(api.client, {
      ...policy,
      maxPages,
      candidateNames: [candidate],
      onMutate: async (): Promise<void> => {
        mutated = true;
      },
    }),
    refused(reason),
  );
  assert.equal(mutated, false);
}
for (const [label, records] of [
  ["ambiguous", [account, account]],
  ["wrong id", [{ ...account, id: "private-other" }]],
  ["wrong name", [{ ...account, name: "private-other" }]],
] as const) {
  test(`${label} account refuses before resource access`, async (): Promise<void> => {
    await withApi(
      async (api): Promise<void> => {
        await rejectMutation(api, "accountMismatch");
        assert.deepEqual(
          api.requests.map((url): string => url.pathname),
          [accountsPath],
        );
      },
      (path): unknown =>
        path === accountsPath
          ? { success: true, result: records, result_info: { total_pages: 1 } }
          : undefined,
    );
  });
}
for (const [label, reason, override] of [
  [
    "failed second page",
    "httpError",
    (page: number): unknown => (page === 2 ? "httpError" : undefined),
  ],
  [
    "short second page",
    "countMismatch",
    (page: number): unknown =>
      page === 2 ? { success: true, result: [], result_info: { page, total_pages: 2 } } : undefined,
  ],
  ["metadata absent", "missingResultInfo", (): unknown => ({ success: true, result: [] })],
  [
    "changed total",
    "paginationDrift",
    (page: number): unknown =>
      page === 2 ? { success: true, result: [], result_info: { page, total_pages: 3 } } : undefined,
  ],
  [
    "cycle",
    "cursorCycle",
    (): unknown => ({ success: true, result: [], result_info: { cursor: "private-cursor" } }),
  ],
  ["bad JSON", "malformedEnvelope", (): unknown => "notJson"],
  ["connection lost", "httpError", (): unknown => "disconnect"],
  ["API refusal", "apiError", (): unknown => ({ success: false, result: [], errors: [token] })],
  ["budget", "maxPagesExceeded", (): unknown => undefined],
] as const) {
  test(`resource listing prevents mutation on ${label}`, async (): Promise<void> => {
    await withApi(
      async (api): Promise<void> => {
        await rejectMutation(api, reason, "new-worker", label === "budget" ? 1 : 5);
        if (label === "cycle")
          assert.equal(api.requests.at(-1)?.searchParams.get("cursor"), "private-cursor");
      },
      (path, page): unknown => (path === prefix + "workers/scripts" ? override(page) : undefined),
    );
  });
}
test("each kind of existing resource and protected names prevent mutation", async (): Promise<void> => {
  await withApi(async (api): Promise<void> => {
    for (const candidate of ["worker-2", "database-2", "cache-2", "object-2"])
      await rejectMutation(api, "nameAlreadyExists", candidate);
    await rejectMutation(api, "neverTouchName", "private-protected");
  });
});

test("split traffic and empty version listings cannot certify a healthy pin", async (): Promise<void> => {
  await withApi(
    async ({ client }): Promise<void> => {
      const { inventory } = await listCloudflareStagingInventory(client, {
        ...policy,
        pinnedVersionId: "version-1",
      });
      assert.equal(inventory.pinnedVersionHealthy, false);
      const unpinned = await listCloudflareStagingInventory(client, policy);
      assert.equal(unpinned.inventory.pinnedVersionHealthy, false);
    },
    (path): unknown => {
      if (path.endsWith("/versions"))
        return { success: true, result: [], result_info: { total_pages: 0 } };
      if (path.endsWith("/deployments"))
        return {
          success: true,
          result: [
            {
              id: "split",
              versions: [
                { version_id: "version-1", percentage: 50 },
                { version_id: "version-2", percentage: 50 },
              ],
            },
          ],
          result_info: { total_pages: 1 },
        };
      return undefined;
    },
  );
});

test("an injected fetch abort is sanitized and the default URL retains the API prefix", async (): Promise<void> => {
  let requested = "";
  const client = createCloudflareApiClient({
    token,
    fetchImpl: async (url): Promise<Response> => {
      requested = String(url);
      throw new DOMException(token, "AbortError");
    },
  });
  await assert.rejects(client.fetchPage("/accounts", { page: 1 }), refused("httpError"));
  assert.equal(requested, "https://api.cloudflare.com/client/v4/accounts?page=1");
});
test("refuses unsafe endpoints and empty tokens without printing them", (): void => {
  for (const baseUrl of [
    "http://private-host",
    "https://private-user:private-password@example.invalid",
    "file:///private-fixture",
    "private-bad-url",
  ]) {
    assert.throws(
      () => createCloudflareApiClient({ baseUrl, token }),
      (error: unknown): boolean => {
        assert.ok(error instanceof Error);
        assertSanitized(error.message + JSON.stringify(error));
        return true;
      },
    );
  }
  assert.throws(() => createCloudflareApiClient({ token: "  " }));
});
test("CLI refuses private error bodies and missing inputs with sanitized stderr", async (): Promise<void> => {
  await withApi(
    async ({ baseUrl }): Promise<void> => {
      for (const value of [token, " "]) {
        const result = await command(
          process.execPath,
          [
            fileURLToPath(new URL("./cloudflare-staging-inventory.ts", import.meta.url)),
            "--base-url",
            baseUrl,
            "--product-pin",
            "fixture",
          ],
          { environment: { CF_API_TOKEN: value, CF_STAGING_APPROVED_ACCOUNT_ID: account.id } },
        );
        assert.equal(result.exit, 1);
        assert.equal(result.stdout, "");
        assertSanitized(result.stderr);
        if (value === token) assert.match(result.stderr, /httpError/);
      }
    },
    (): unknown => "httpError",
  );
});
