import assert from "node:assert/strict";
import { ChildProcess } from "node:child_process";
import { channel } from "node:diagnostics_channel";
import { once } from "node:events";
import { mkdtempDisposable, readFile, readdir, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { z } from "zod";
import { fingerprint } from "../machines/owned-process.ts";
import { Receipt } from "../receipt.ts";
import { IncompleteListingError } from "./cloudflare-listing-guard.ts";
import {
  createCloudflareApiClient,
  createGuardedStagingDeploy,
  type CloudflareApiClient,
} from "./cloudflare-staging-inventory.ts";
import { StagingDeploy, type StagingDeployMutationGuard } from "./staging-deploy.ts";

// Observe spawn itself, even if the deploy preload fails before running its script.
async function observeChildren(run: () => Promise<void>): Promise<ChildProcess[]> {
  const children: ChildProcess[] = [];
  const processes = channel("child_process");
  function recordChild(message: unknown): void {
    if (
      typeof message === "object" &&
      message !== null &&
      "process" in message &&
      message.process instanceof ChildProcess
    )
      children.push(message.process);
  }
  processes.subscribe(recordChild);
  try {
    await run();
    return children;
  } finally {
    processes.unsubscribe(recordChild);
  }
}

test("incomplete inventory stops StagingDeploy before the deploy process starts", async (): Promise<void> => {
  await using directory = await mkdtempDisposable(join(tmpdir(), "deploy-inventory-"));
  const inventory = {
    complete: false,
    productPin: "fixture-pin",
    pinnedVersionHealthy: true,
    versions: [],
    activeWeights: [],
    rawNamespaces: [],
  };
  const executable = { path: process.execPath, sha256: await fingerprint(process.execPath) };
  const inventoryArguments = ["--eval", "console.log(process.argv[1])", JSON.stringify(inventory)];
  const deployScript = "process.exit(0)";
  const deploy = new StagingDeploy(
    {
      executable,
      inventoryArguments,
      arguments: ["--eval", deployScript],
      cwd: directory.path,
      timeoutSeconds: 10,
      cfBundle: executable,
      undiciFactoryExport: "unused",
    },
    new Receipt(directory.path),
    inventory.productPin,
    cleanGuard,
  );

  const children = await observeChildren(async (): Promise<void> => {
    await assert.rejects(deploy.run(), (error: unknown): boolean => {
      assert.ok(error instanceof z.ZodError);
      assert.deepEqual(
        error.issues.map((issue): PropertyKey[] => issue.path),
        [["complete"]],
      );
      return true;
    });
  });

  const invocations = children.map((child): string[] => child.spawnargs);
  const deployInvocations = invocations.filter((args): boolean => args.includes(deployScript));
  assert.equal(deployInvocations.length, 0);
  assert.deepEqual(invocations, [[process.execPath, ...inventoryArguments]]);
});

const accountId = "0000000000000000000000000000cafe";
const fixtureToken = "private-synthetic-token";
const approvedAccount = { id: accountId, name: "private-fixture" };
const deployScript = "process.exitCode = 0";
const deployPolicy = {
  approvedAccountId: accountId,
  approvedAccountName: approvedAccount.name,
  neverTouchNames: ["private-protected"],
  candidateNames: ["new-fixture"],
};
const cleanGuard: StagingDeployMutationGuard = {
  ...deployPolicy,
  fetchAccounts: async (): Promise<(typeof approvedAccount)[]> => [approvedAccount],
};

function checkRedaction(text: string): void {
  for (const sensitive of [accountId, fixtureToken, "private-"])
    assert.ok(!text.includes(sensitive));
}

type DeployScenario = {
  readonly directory: string;
  readonly inventoryArguments: string[];
  readonly refusal?: string;
} & ({ readonly guard: StagingDeployMutationGuard } | { readonly client: CloudflareApiClient });

async function fixtureDeclaration(
  directory: string,
  inventoryArguments: string[],
): Promise<StagingDeploy["declaration"]> {
  const bundle = join(directory, "fixture-bundle.ts");
  await writeFile(bundle, "export function createClient() { return { fetch: globalThis.fetch }; }");
  return {
    executable: { path: process.execPath, sha256: await fingerprint(process.execPath) },
    arguments: ["--eval", deployScript],
    inventoryArguments,
    cwd: directory,
    timeoutSeconds: 10,
    cfBundle: { path: bundle, sha256: await fingerprint(bundle) },
    undiciFactoryExport: "createClient",
  };
}

async function observeDeploy(scenario: DeployScenario): Promise<string[]> {
  const { directory, inventoryArguments, refusal } = scenario;
  const declaration = await fixtureDeclaration(directory, inventoryArguments);
  const receipt = new Receipt(directory);
  const deploy =
    "client" in scenario
      ? createGuardedStagingDeploy({
          ...deployPolicy,
          declaration,
          receipt,
          productPin: "fixture-pin",
          client: scenario.client,
        })
      : new StagingDeploy(declaration, receipt, "fixture-pin", scenario.guard);
  const children = await observeChildren(async (): Promise<void> => {
    if (refusal === undefined) assert.equal((await deploy.run()).kind, "deployed");
    else
      await assert.rejects(deploy.run(), (error: unknown): boolean => {
        assert.ok(error instanceof Error);
        checkRedaction(error.message + JSON.stringify(error));
        if (refusal === "deployment inventory unavailable") assert.equal(error.message, refusal);
        else {
          assert.ok(error instanceof IncompleteListingError);
          assert.equal(error.reason, refusal);
        }
        return true;
      });
  });
  const deployInvocations = children.filter((child): boolean =>
    child.spawnargs.includes(deployScript),
  );
  assert.equal(deployInvocations.length, refusal === undefined ? 1 : 0);
  const inventories = children.filter((child): boolean => !child.spawnargs.includes(deployScript));
  assert.equal(inventories.length, refusal === undefined ? 2 : 1);
  for (const child of inventories) {
    assert.deepEqual(child.spawnargs, [process.execPath, ...inventoryArguments]);
    assert.equal(child.exitCode, refusal === "deployment inventory unavailable" ? 1 : 0);
  }
  const files = (await readdir(directory)).filter((file): boolean => /\.jsonl?$/.test(file));
  for (const file of files) checkRedaction(await readFile(join(directory, file), "utf8"));
  return files;
}

function fixtureArguments(
  totalPages: number,
  existingNames: readonly string[] | undefined,
): string[] {
  const completePage = {
    success: true,
    result: [approvedAccount],
    result_info: { page: 1, total_pages: 1 },
  };
  return [
    "--eval",
    "console.log(process.argv[1])",
    JSON.stringify({
      complete: true,
      productPin: "fixture-pin",
      pinnedVersionHealthy: true,
      versions: [],
      activeWeights: [],
      rawNamespaces: [],
      existingNames,
      rawCloudflarePages: [
        completePage,
        { ...completePage, result_info: { total_pages: totalPages } },
      ],
    }),
  ];
}

test("even a later truncated raw page prevents both saving and spawning", async (): Promise<void> => {
  await using directory = await mkdtempDisposable(join(tmpdir(), "deploy-pages-"));
  assert.deepEqual(
    await observeDeploy({
      directory: directory.path,
      inventoryArguments: fixtureArguments(2, []),
      guard: cleanGuard,
      refusal: "truncatedPages",
    }),
    [],
  );
});

test("guarded deployment refuses an omitted name inventory before spawn", async (): Promise<void> => {
  await using directory = await mkdtempDisposable(join(tmpdir(), "deploy-missing-names-"));
  await observeDeploy({
    directory: directory.path,
    inventoryArguments: fixtureArguments(1, undefined),
    guard: cleanGuard,
    refusal: "malformedEnvelope",
  });
});

function malformedGuard(error: unknown): boolean {
  assert.ok(error instanceof IncompleteListingError);
  assert.equal(error.reason, "malformedEnvelope");
  checkRedaction(error.message + JSON.stringify(error));
  return true;
}

const unusedArtifact = { path: "/unused", sha256: "0".repeat(64) };
const unusedDeclaration: StagingDeploy["declaration"] = {
  executable: unusedArtifact,
  cfBundle: unusedArtifact,
  arguments: [],
  inventoryArguments: [],
  cwd: "/unused",
  timeoutSeconds: 10,
  undiciFactoryExport: "unused",
};

test("missing or malformed deploy guards refuse construction without spawning", async (): Promise<void> => {
  const args = [unusedDeclaration, new Receipt(unusedDeclaration.cwd), "fixture-pin"];
  const children = await observeChildren(async (): Promise<void> => {
    assert.throws(() => Reflect.construct(StagingDeploy, args), malformedGuard);
    for (const invalid of [
      null,
      { ...cleanGuard, approvedAccountId: "" },
      { ...cleanGuard, approvedAccountId: " private-id " },
      { ...cleanGuard, approvedAccountName: "  " },
      { ...cleanGuard, approvedAccountName: "private-name " },
      { ...cleanGuard, fetchAccounts: fixtureToken },
      { ...cleanGuard, neverTouchNames: fixtureToken },
      { ...cleanGuard, neverTouchNames: ["private-test", ""] },
      { ...cleanGuard, candidateNames: null },
      { ...cleanGuard, candidateNames: ["  "] },
      { ...cleanGuard, candidateNames: [42] },
    ]) {
      assert.throws(() => Reflect.construct(StagingDeploy, [...args, invalid]), malformedGuard);
    }
  });
  assert.equal(children.length, 0);
});

for (const [field, padded] of [
  ["neverTouchNames", " private-protected"],
  ["candidateNames", "private-protected "],
] as const) {
  test(`padded ${field} refuse construction before spawn`, async (): Promise<void> => {
    const guard = { ...cleanGuard, [field]: [padded] };
    const receipt = new Receipt(unusedDeclaration.cwd);
    const children = await observeChildren(async (): Promise<void> => {
      assert.throws(
        () => new StagingDeploy(unusedDeclaration, receipt, "fixture-pin", guard),
        malformedGuard,
      );
    });
    assert.equal(children.length, 0);
  });
}

test("run revalidates the guard before fingerprinting or spawning inventory", async (): Promise<void> => {
  const receipt = new Receipt(unusedDeclaration.cwd);
  const deploy = new StagingDeploy(unusedDeclaration, receipt, "fixture-pin", cleanGuard);
  assert.ok(Reflect.set(deploy, "mutationGuard", { ...cleanGuard, approvedAccountId: "" }));
  const children = await observeChildren(async (): Promise<void> => {
    await assert.rejects(deploy.run(), malformedGuard);
  });
  assert.equal(children.length, 0);
});

test("run enforces the original protected and candidate names after caller edits", async (): Promise<void> => {
  await using directory = await mkdtempDisposable(join(tmpdir(), "deploy-snapshot-"));
  const inventoryArguments = fixtureArguments(1, []);
  const declaration = await fixtureDeclaration(directory.path, inventoryArguments);
  const guard = {
    ...cleanGuard,
    neverTouchNames: ["private-protected"],
    candidateNames: ["private-protected"],
  };
  const deploy = new StagingDeploy(declaration, new Receipt(directory.path), "fixture-pin", guard);
  guard.neverTouchNames.length = 0;
  guard.candidateNames[0] = "new-fixture";
  guard.approvedAccountId = "private-other";

  const children = await observeChildren(async (): Promise<void> => {
    await assert.rejects(deploy.run(), (error: unknown): boolean => {
      assert.ok(error instanceof IncompleteListingError);
      assert.equal(error.reason, "neverTouchName");
      checkRedaction(error.message + JSON.stringify(error));
      return true;
    });
  });
  assert.deepEqual(
    children.map((child): string[] => child.spawnargs),
    [[process.execPath, ...inventoryArguments]],
  );
});

for (const [reason, overrides] of [
  ["accountMismatch", { approvedAccountId: "private-wrong" }],
  [
    "accountMismatch",
    {
      fetchAccounts: async (): Promise<(typeof approvedAccount)[]> => [
        approvedAccount,
        { ...approvedAccount, id: "private-other" },
      ],
    },
  ],
  [
    "httpError",
    {
      fetchAccounts: async (): Promise<never> => {
        throw new Error(fixtureToken);
      },
    },
  ],
  ["neverTouchName", { candidateNames: ["private-protected"] }],
  ["nameAlreadyExists", { candidateNames: ["existing-worker"] }],
] as const) {
  const label =
    reason === "accountMismatch" && "fetchAccounts" in overrides ? "multiple accounts" : reason;
  test(`a complete inventory cannot bypass the deploy guard for ${label}`, async (): Promise<void> => {
    await using directory = await mkdtempDisposable(join(tmpdir(), "deploy-guard-"));
    const files = await observeDeploy({
      directory: directory.path,
      inventoryArguments: fixtureArguments(1, ["existing-worker"]),
      guard: { ...cleanGuard, ...overrides },
      refusal: reason,
    });
    assert.equal(files.length, 1);
    assert.match(files[0] ?? "", /^deployment-.*-before\.json$/);
  });
}

for (const [label, refusal] of [
  ["single account", undefined],
  ["two accounts", "accountMismatch"],
  ["repeated first page", "truncatedPages"],
  ["missing metadata", "missingResultInfo"],
] as const) {
  test(`guarded deploy factory checks /accounts over HTTP: ${label}`, async (): Promise<void> => {
    await using directory = await mkdtempDisposable(join(tmpdir(), "deploy-accounts-"));
    const requests: string[] = [];
    await using server = createServer((req, res): void => {
      requests.push(req.url ?? "");
      if (req.headers.authorization !== `Bearer ${fixtureToken}`) {
        res.writeHead(403).end();
        return;
      }
      const result =
        label === "two accounts" ? [approvedAccount, { id: "private-other" }] : [approvedAccount];
      const info =
        label === "missing metadata"
          ? undefined
          : { page: 1, total_pages: label === "repeated first page" ? 2 : 1 };
      res.end(JSON.stringify({ success: true, result, result_info: info }));
    });
    server.listen(0, "127.0.0.1");
    await once(server, "listening");
    const address = server.address();
    assert.ok(address && typeof address !== "string");
    const client = createCloudflareApiClient({
      token: fixtureToken,
      baseUrl: `http://127.0.0.1:${address.port}`,
    });
    const files = await observeDeploy({
      directory: directory.path,
      inventoryArguments: fixtureArguments(1, []),
      client,
      ...(refusal === undefined ? {} : { refusal }),
    });
    assert.deepEqual(
      requests,
      label === "repeated first page"
        ? ["/accounts?page=1", "/accounts?page=2"]
        : ["/accounts?page=1"],
    );
    assert.equal(
      files.some((file): boolean => file.endsWith("-after-1.json")),
      refusal === undefined,
    );
  });
}

function fixtureListing(path: string, page: number, twoAccounts: boolean): unknown {
  const success = { success: true, errors: [], messages: [] };
  const root = `/accounts/${accountId}`;
  const scripts = `${root}/workers/scripts`;
  if (path === scripts)
    return {
      ...success,
      result: [{ id: "worker-1", discarded: fixtureToken }, { id: "worker-2" }],
    };
  if (path === `${scripts}/worker-1/versions`)
    return {
      ...success,
      result: { items: [{ id: "version-1" }] },
    };
  if (path === `${scripts}/worker-1/deployments`)
    return {
      ...success,
      result: {
        deployments: [
          { id: "deployment", versions: [{ version_id: "version-1", percentage: 100 }] },
        ],
      },
      result_info: { page: 1, per_page: 10, count: 1, total_count: 25, total_pages: 3 },
    };
  if (path === `${root}/d1/database`)
    return {
      ...success,
      result: [{ uuid: `db-${page}`, name: `database-${page}` }],
      result_info: { page, total_pages: 2, total_count: 2 },
    };
  const result =
    path === "/accounts"
      ? twoAccounts
        ? [approvedAccount, approvedAccount]
        : [approvedAccount]
      : [];
  return { ...success, result, result_info: { page, total_pages: 1, total_count: result.length } };
}

for (const scenario of [
  "success",
  "second page fails",
  "two accounts",
  "existing resource",
] as const) {
  test(`inventory subprocess and deployer with loopback Cloudflare: ${scenario}`, async (): Promise<void> => {
    await using directory = await mkdtempDisposable(join(tmpdir(), "deploy-loopback-"));
    const paths: string[] = [];
    const server = createServer((req, res): void => {
      const url = new URL(req.url ?? "/", "http://127.0.0.1");
      paths.push(url.pathname);
      const page = Number(url.searchParams.get("page"));
      if (
        req.headers.authorization !== `Bearer ${fixtureToken}` ||
        (scenario === "second page fails" && page === 2)
      ) {
        res.writeHead(500).end(fixtureToken);
        return;
      }
      res.end(JSON.stringify(fixtureListing(url.pathname, page, scenario === "two accounts")));
    });
    process.env.FIXTURE_DEPLOY_TOKEN = fixtureToken;
    process.env.FIXTURE_DEPLOY_ACCOUNT = accountId;
    try {
      server.listen(0, "127.0.0.1");
      await once(server, "listening");
      const address = server.address();
      assert.ok(address && typeof address !== "string");
      const inventoryArguments = [
        fileURLToPath(new URL("./cloudflare-staging-inventory.ts", import.meta.url)),
        "--base-url",
        `http://127.0.0.1:${address.port}`,
        "--product-pin",
        "fixture-pin",
        "--token-env",
        "FIXTURE_DEPLOY_TOKEN",
        "--approved-account-id-env",
        "FIXTURE_DEPLOY_ACCOUNT",
        "--worker-name",
        "worker-1",
        "--pinned-version-id",
        "version-1",
      ];
      const existing = scenario === "existing resource";
      const files = await observeDeploy({
        directory: directory.path,
        inventoryArguments,
        guard: existing ? { ...cleanGuard, candidateNames: ["worker-2"] } : cleanGuard,
        ...(scenario === "success"
          ? {}
          : { refusal: existing ? "nameAlreadyExists" : "deployment inventory unavailable" }),
      });
      if (scenario === "success" || existing) {
        const before = files.find((file): boolean => file.endsWith("-before.json"));
        assert.ok(before);
        const saved = z
          .object({ existingNames: z.array(z.string()), pinnedVersionHealthy: z.literal(true) })
          .parse(JSON.parse(await readFile(join(directory.path, before), "utf8")));
        assert.deepEqual(saved.existingNames, ["database-1", "database-2", "worker-1", "worker-2"]);
        assert.equal(
          files.some((file): boolean => file.endsWith("-after-1.json")),
          !existing,
        );
        assert.equal(
          paths.filter((path): boolean => path === "/accounts").length,
          existing ? 1 : 2,
        );
      } else {
        assert.equal(files.length, 0);
        assert.equal(paths.length, scenario === "two accounts" ? 1 : 4);
      }
    } finally {
      delete process.env.FIXTURE_DEPLOY_TOKEN;
      delete process.env.FIXTURE_DEPLOY_ACCOUNT;
      await server[Symbol.asyncDispose]();
    }
  });
}
