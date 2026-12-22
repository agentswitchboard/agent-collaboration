import assert from "node:assert/strict";
import { once } from "node:events";
import { createServer } from "node:http";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { z } from "zod";
import { command } from "../machines/owned-process.ts";
import {
  IncompleteListingError,
  type IncompleteListingReason,
} from "./cloudflare-listing-guard.ts";
import {
  createCloudflareApiClient,
  createCloudflareStagingMutationGuard,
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
  perPage: 2,
  neverTouchNames: ["private-protected"],
  candidateNames: ["new-worker"],
};
const prefix = `/client/v4/accounts/${account.id}/`;
const accountsPath = "/client/v4/accounts";
const scriptsPath = prefix + "workers/scripts";
const versionsPath = scriptsPath + "/test%2Fname/versions";
const deploymentsPath = scriptsPath + "/test%2Fname/deployments";
const databasePath = prefix + "d1/database";
const paginated = [
  accountsPath,
  databasePath,
  prefix + "storage/kv/namespaces",
  prefix + "workers/durable_objects/namespaces",
  versionsPath,
];
const success = { success: true, errors: [], messages: [] };
function envelope(result: unknown, info?: Record<string, unknown>): unknown {
  return { ...success, result, result_info: info };
}
const onePage = { total_pages: 1 };
const extraPage = { total_pages: 2 };
const nextCursor = { cursor: "private-next" };
const versions = [{ id: "version-1" }, { id: "version-2" }, { id: "version-3" }];
const workers = [{ id: "worker-1", unused: token }, { id: "worker-2" }];
const deployments = [1, 2].map((number) => ({
  id: `deployment-${number}`,
  versions: [{ version_id: `version-${number}`, percentage: 100 }],
}));
function replyFor(path: string, page: number, perPage: number): unknown {
  if (path === scriptsPath) return envelope(workers);
  if (path === versionsPath)
    return envelope({ items: versions.slice((page - 1) * perPage, page * perPage) });
  if (path === deploymentsPath) return envelope({ deployments });
  if (path === accountsPath)
    return envelope(page === 1 ? [account] : [], { page, total_count: 1, total_pages: 2 });
  const records: Record<string, unknown> = {
    "d1/database": { uuid: `db-${page}`, name: `database-${page}` },
    "storage/kv/namespaces": { id: `kv-${3 - page}`, title: `cache-${3 - page}` },
    "workers/durable_objects/namespaces": {
      id: `do-${page}`,
      name: page === 1 ? "worker-1" : "object-2",
    },
  };
  const record = records[path.slice(prefix.length)];
  return envelope([record], { page, count: 1, total_count: 2, total_pages: 2 });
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
    const perPage = Number(url.searchParams.get("per_page") ?? 50);
    const response = override?.(url.pathname, page) ?? replyFor(url.pathname, page, perPage);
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
function queries(requests: URL[], path: string): Record<string, string>[] {
  return requests
    .filter((url): boolean => url.pathname === path)
    .map((url): Record<string, string> => Object.fromEntries(url.searchParams));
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
test("the deploy guard honors account pagination and its request budget", async (): Promise<void> => {
  await withApi(async ({ client, requests }): Promise<void> => {
    const limited = createCloudflareStagingMutationGuard(client, { ...policy, maxPages: 1 });
    await assert.rejects(limited.fetchAccounts(), refused("maxPagesExceeded"));
    assert.equal(requests.length, 1);
    const guard = createCloudflareStagingMutationGuard(client, { ...policy, maxPages: 2 });
    assert.deepEqual(await guard.fetchAccounts(), [account]);
    assert.deepEqual(queries(requests, accountsPath), [
      { page: "1", per_page: "2" },
      { page: "1", per_page: "2" },
      { page: "2", per_page: "2" },
    ]);
  });
});
test("guarded inventory follows only paginated endpoints and reads the latest deployment", async (): Promise<void> => {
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
    assert.deepEqual(inventory.versions, versions);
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
    assert.deepEqual(
      requests.slice(0, 2).map((url): string => url.pathname),
      [accountsPath, accountsPath],
    );
    assert.equal(requests.length, 12);
    for (const endpoint of [scriptsPath, deploymentsPath])
      assert.deepEqual(queries(requests, endpoint), [{}]);
    for (const endpoint of paginated)
      assert.deepEqual(queries(requests, endpoint), [
        { page: "1", per_page: "2" },
        { page: "2", per_page: "2" },
      ]);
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
      (path): unknown => (path === accountsPath ? envelope(records, onePage) : undefined),
    );
  });
}
for (const [label, reason, failedPage, body] of [
  ["failed second page", "httpError", 2, "httpError"],
  ["short second page", "countMismatch", 2, envelope([], { page: 2, total_pages: 2 })],
  ["metadata absent", "missingResultInfo", 1, envelope([])],
  ["changed total", "paginationDrift", 2, envelope([], { page: 2, total_pages: 3 })],
  ["cycle", "cursorCycle", "all", envelope([], { cursor: "private-cursor" })],
  ["bad JSON", "malformedEnvelope", 1, "notJson"],
  ["connection lost", "httpError", 1, "disconnect"],
  ["API refusal", "apiError", 1, { success: false, result: [], errors: [token] }],
  ["budget", "maxPagesExceeded", 1, undefined],
] as const) {
  test(`resource listing prevents mutation on ${label}`, async (): Promise<void> => {
    await withApi(
      async (api): Promise<void> => {
        await rejectMutation(api, reason, "new-worker", label === "budget" ? 1 : 5);
        assert.equal(api.requests.at(-1)?.pathname, databasePath);
        if (label === "cycle")
          assert.equal(api.requests.at(-1)?.searchParams.get("cursor"), "private-cursor");
      },
      (path, page): unknown => {
        if (path === accountsPath) return envelope([account], onePage);
        return path === databasePath && (failedPage === "all" || failedPage === page)
          ? body
          : undefined;
      },
    );
  });
}
test("an additional account on page two prevents every resource request", async (): Promise<void> => {
  await withApi(
    async (api): Promise<void> => {
      await rejectMutation(api, "accountMismatch");
      assert.deepEqual(
        api.requests.map((url): string => url.pathname),
        [accountsPath, accountsPath],
      );
    },
    (path, page): unknown => {
      if (path !== accountsPath) return undefined;
      const record = page === 1 ? account : { id: "private-other" };
      return envelope([record], { page, total_pages: 2, total_count: 2 });
    },
  );
});

const items = [{ id: "v1" }];
const versionPage = { ...success, result: { items } };
for (const [label, path, body, reason] of [
  ["scripts HTTP error", scriptsPath, "httpError", "httpError"],
  ["scripts extra page", scriptsPath, envelope(workers, extraPage), "truncatedPages"],
  ["scripts cursor", scriptsPath, envelope(workers, nextCursor), "truncatedCursor"],
  ["scripts count", scriptsPath, envelope(workers, { total_count: 3 }), "countMismatch"],
  ["scripts full page", scriptsPath, envelope(workers, { per_page: 2 }), "truncatedPages"],
  ["bare versions", versionsPath, envelope(items, onePage), "malformedEnvelope"],
  ["missing items", versionsPath, envelope({}), "malformedEnvelope"],
  ["non-array items", versionsPath, envelope({ items: {} }), "malformedEnvelope"],
  ["invalid version", versionsPath, envelope({ items: [{ id: "" }] }), "malformedEnvelope"],
  ["versions wrong count", versionsPath, envelope({ items }, { count: 2 }), "pageCountMismatch"],
  ["versions wrong page", versionsPath, envelope({ items }, { page: 2 }), "truncatedPages"],
  ["versions API error", versionsPath, { ...versionPage, success: false }, "apiError"],
  ["errors on success", versionsPath, { ...versionPage, errors: [token] }, "apiError"],
  ["invalid success", versionsPath, { ...versionPage, success: 1 }, "malformedEnvelope"],
  ["unknown key", versionsPath, { ...versionPage, extra: 1 }, "malformedEnvelope"],
  ["invalid messages", versionsPath, { ...versionPage, messages: 1 }, "malformedEnvelope"],
  ["invalid errors", versionsPath, { ...versionPage, errors: 1 }, "malformedEnvelope"],
  ["versions HTTP error", versionsPath, "httpError", "httpError"],
  ["bare deployments", deploymentsPath, envelope(deployments, onePage), "malformedEnvelope"],
  ["missing deployments", deploymentsPath, envelope({ items }), "malformedEnvelope"],
  ["empty deployments", deploymentsPath, envelope({ deployments: [] }), "malformedEnvelope"],
  ["deployments HTTP error", deploymentsPath, "httpError", "httpError"],
  ["deployment failure", deploymentsPath, { success: false, result: { deployments } }, "apiError"],
  [
    "invalid metadata",
    deploymentsPath,
    envelope({ deployments }, { count: "1" }),
    "malformedEnvelope",
  ],
  ["wrong count", deploymentsPath, envelope({ deployments }, { count: 1 }), "pageCountMismatch"],
  ["wrong page", deploymentsPath, envelope({ deployments }, { page: 2 }), "truncatedPages"],
] as const) {
  test(`mutation refuses ${label}`, async (): Promise<void> => {
    await withApi(
      async (api): Promise<void> => {
        await rejectMutation(api, reason);
        assert.equal(api.requests.at(-1)?.pathname, path);
      },
      (requested): unknown => {
        if (requested === versionsPath && path === deploymentsPath) return envelope({ items });
        return requested === path ? body : undefined;
      },
    );
  });
}

for (const ending of ["short", "empty"] as const) {
  test(`versions with page and per_page stop at the limit on page two (${ending})`, async (): Promise<void> => {
    const last = ending === "short" ? versions.slice(2) : [];
    await withApi(
      async ({ client, requests }): Promise<void> => {
        const { inventory } = await listCloudflareStagingInventory(client, {
          ...policy,
          maxPages: 2,
        });
        assert.deepEqual(inventory.versions, [...versions.slice(0, 2), ...last]);
        assert.deepEqual(queries(requests, versionsPath), [
          { page: "1", per_page: "2" },
          { page: "2", per_page: "2" },
        ]);
      },
      (path, page): unknown =>
        path === versionsPath
          ? envelope({ items: page === 1 ? versions.slice(0, 2) : last }, { page, per_page: 2 })
          : undefined,
    );
  });
}
test("full versions at the page limit prevent mutation and deployment lookup", async (): Promise<void> => {
  await withApi(
    async (api): Promise<void> => {
      await rejectMutation(api, "maxPagesExceeded", "new-worker", 2);
      assert.deepEqual(
        api.requests.slice(-2).map((url): string => url.pathname),
        [versionsPath, versionsPath],
      );
      assert.equal(api.requests.at(-1)?.searchParams.get("page"), "2");
    },
    (path): unknown =>
      path === versionsPath ? envelope({ items: versions.slice(0, 2) }) : undefined,
  );
});
test("library refuses invalid page sizes and budgets", async (): Promise<void> => {
  await withApi(async ({ client }): Promise<void> => {
    for (const value of [0, -1, 1.5, Number.MAX_SAFE_INTEGER + 1]) {
      const list = (limits: { perPage?: number; maxPages?: number }): Promise<unknown> =>
        listCloudflareStagingInventory(client, { ...policy, ...limits });
      await assert.rejects(list({ perPage: value }), refused("malformedEnvelope"));
      await assert.rejects(list({ maxPages: value }), refused("maxPagesExceeded"));
    }
  });
});
test("only versions receive a default per_page", async (): Promise<void> => {
  await withApi(async ({ client, requests }): Promise<void> => {
    const { workerName, approvedAccountId, productPin } = policy;
    const { inventory } = await listCloudflareStagingInventory(client, {
      workerName,
      approvedAccountId,
      productPin,
    });
    assert.deepEqual(inventory.versions, versions);
    for (const path of paginated) {
      const pages = requests.filter((url): boolean => url.pathname === path);
      assert.ok(pages.length > 0);
      for (const url of pages)
        assert.equal(url.searchParams.get("per_page"), path === versionsPath ? "50" : null);
    }
  });
});
const history = { page: 1, per_page: 10, count: 1, total_count: 100, total_pages: 100 };
for (const [label, info] of [
  ["multi-page deployment history", history],
  ["deployment cursor", nextCursor],
] as const) {
  test(`${label} still yields the latest active deployment`, async (): Promise<void> => {
    await withApi(
      async ({ client, requests }): Promise<void> => {
        const { inventory } = await listCloudflareStagingInventory(client, {
          ...policy,
          pinnedVersionId: "version-1",
        });
        assert.deepEqual(inventory.versions, [{ id: "version-1" }]);
        assert.deepEqual(inventory.activeWeights, [{ version_id: "version-1", percentage: 100 }]);
        assert.equal(inventory.pinnedVersionHealthy, true);
        assert.deepEqual(queries(requests, deploymentsPath), [{}]);
      },
      (path): unknown => {
        if (path === versionsPath) return envelope({ items: versions.slice(0, 1) });
        if (path === deploymentsPath)
          return envelope({ deployments: deployments.slice(0, 1) }, info);
        return undefined;
      },
    );
  });
}
test("a populated listing alone cannot prove a pin with no worker or version specified", async (): Promise<void> => {
  await withApi(async ({ client }): Promise<void> => {
    const { approvedAccountId, productPin } = policy;
    for (const input of [
      policy,
      { approvedAccountId, productPin },
      { approvedAccountId, productPin, pinnedVersionId: "version-1" },
    ]) {
      const { inventory } = await listCloudflareStagingInventory(client, input);
      assert.equal(inventory.pinnedVersionHealthy, false);
    }
  });
});
test("each kind of existing resource and protected names prevent mutation", async (): Promise<void> => {
  await withApi(async (api): Promise<void> => {
    for (const candidate of ["worker-2", "database-2", "cache-2", "object-2"])
      await rejectMutation(api, "nameAlreadyExists", candidate);
    await rejectMutation(api, "neverTouchName", "private-protected");
  });
});

for (const [pinWeight, otherWeight, secondId, healthy] of [
  [50, 50, "version-2", false],
  [100, 1, "version-2", false],
  [100, 100, "version-1", false],
  [100, 0, "version-2", true],
] as const) {
  test(`latest deployment weights ${pinWeight}/${otherWeight} with a named pin`, async (): Promise<void> => {
    const weights = [
      { version_id: "version-1", percentage: pinWeight },
      { version_id: secondId, percentage: otherWeight },
    ];
    await withApi(
      async ({ client }): Promise<void> => {
        const { inventory } = await listCloudflareStagingInventory(client, {
          ...policy,
          pinnedVersionId: "version-1",
        });
        assert.equal(inventory.pinnedVersionHealthy, healthy);
        assert.deepEqual(inventory.activeWeights, weights);
        const unpinned = await listCloudflareStagingInventory(client, policy);
        assert.equal(unpinned.inventory.pinnedVersionHealthy, false);
      },
      (path): unknown => {
        if (path === versionsPath && pinWeight === 50)
          return envelope({ items: [] }, { total_pages: 0 });
        if (path === deploymentsPath)
          return envelope({ deployments: [{ id: "split", versions: weights }] }, onePage);
        return undefined;
      },
    );
  });
}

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
interface CliOptions {
  readonly maxPages?: string;
  readonly name?: string;
  readonly perPage?: string;
}
const inventoryScript = fileURLToPath(
  new URL("./cloudflare-staging-inventory.ts", import.meta.url),
);
function inventoryCli(baseUrl: string, options: CliOptions = {}): ReturnType<typeof command> {
  const args = [
    inventoryScript,
    `--base-url=${baseUrl}`,
    `--product-pin=${policy.productPin}`,
    "--approved-account-name-env=FIXTURE_NAME",
    `--worker-name=${policy.workerName}`,
    "--pinned-version-id=version-1",
    `--per-page=${options.perPage ?? "10"}`,
    `--max-pages=${options.maxPages ?? "2"}`,
  ];
  const environment = {
    CF_API_TOKEN: token,
    CF_STAGING_APPROVED_ACCOUNT_ID: account.id,
    FIXTURE_NAME: options.name ?? account.name,
  };
  return command(process.execPath, args, { environment });
}
test("inventory CLI honors account name, page limits, worker and pinned version", async (): Promise<void> => {
  await withApi(async ({ baseUrl, requests }): Promise<void> => {
    const result = await inventoryCli(baseUrl);
    assert.equal(result.exit, 0);
    assert.equal(result.stderr, "");
    assertSanitized(result.stdout);
    const inventory = z
      .object({
        pinnedVersionHealthy: z.boolean(),
        versions: z.array(z.object({ id: z.string() })),
      })
      .parse(JSON.parse(result.stdout));
    assert.equal(inventory.pinnedVersionHealthy, true);
    assert.deepEqual(inventory.versions, versions);
    assert.deepEqual(queries(requests, versionsPath), [{ page: "1", per_page: "10" }]);
    for (const [limit, name, reason] of [
      ["1", account.name, "maxPagesExceeded"],
      ["2", "private-wrong", "accountMismatch"],
    ] as const) {
      const refusal = await inventoryCli(baseUrl, { maxPages: limit, name });
      assert.equal(refusal.exit, 1);
      assert.equal(refusal.stdout, "");
      assertSanitized(refusal.stderr);
      assert.equal(refusal.stderr.trim(), reason);
    }
  });
});
test("CLI rejects invalid page sizes before HTTP and accepts the upper bound", async (): Promise<void> => {
  await withApi(async ({ baseUrl, requests }): Promise<void> => {
    for (const perPage of ["1", "9", "10.5", "101"]) {
      const refusal = await inventoryCli(baseUrl, { perPage });
      assert.equal(refusal.exit, 1);
      assert.equal(refusal.stdout, "");
      assertSanitized(refusal.stderr);
      assert.equal(requests.length, 0);
    }
    assert.equal((await inventoryCli(baseUrl, { perPage: "100" })).exit, 0);
  });
});
for (const [label, secret] of [
  ["token", token],
  ["account ID", account.id],
] as const) {
  test(`inventory CLI suppresses a script ID containing the ${label}`, async (): Promise<void> => {
    await withApi(
      async ({ baseUrl, requests }): Promise<void> => {
        const result = await inventoryCli(baseUrl);
        assert.equal(requests.at(-1)?.pathname, deploymentsPath);
        assert.equal(result.exit, 1);
        assert.equal(result.stdout, "");
        assertSanitized(result.stderr);
        assert.equal(result.stderr.trim(), "Inventory unavailable");
      },
      (path): unknown =>
        path === scriptsPath ? { ...success, result: [{ id: `worker-${secret}` }] } : undefined,
    );
  });
}
test("CLI refuses private error bodies and missing inputs with sanitized stderr", async (): Promise<void> => {
  await withApi(
    async ({ baseUrl }): Promise<void> => {
      for (const value of [token, " "]) {
        const result = await command(
          process.execPath,
          [inventoryScript, "--base-url", baseUrl, "--product-pin", "fixture"],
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
