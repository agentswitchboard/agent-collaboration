import { parseArgs } from "node:util";
import { z } from "zod";
import type { Target } from "../declaration.ts";
import type { Receipt } from "../receipt.ts";
import { StagingDeploy, type StagingDeployMutationGuard } from "./staging-deploy.ts";
import {
  assertCompleteCloudflarePage,
  fetchCompleteCloudflareListing,
  guardStagingMutation,
  IncompleteListingError,
} from "./cloudflare-listing-guard.ts";

export interface CloudflareApiPageRequest {
  readonly page: number;
  readonly perPage?: number;
  readonly cursor?: string;
}
interface ApiResponse {
  readonly status: number;
  readonly body: unknown;
}
export interface CloudflareApiClient {
  fetchPage(path: string, query?: CloudflareApiPageRequest): Promise<ApiResponse>;
}
interface ClientOptions {
  readonly baseUrl?: string;
  readonly token: string;
  readonly fetchImpl?: typeof fetch;
  readonly timeoutMs?: number;
}
export function createCloudflareApiClient(options: ClientOptions): CloudflareApiClient {
  const { token, fetchImpl = fetch, timeoutMs = 30000 } = options;
  const baseUrl = options.baseUrl ?? "https://api.cloudflare.com/client/v4";
  if (!token.trim() || !URL.canParse(baseUrl)) throw new Error("Invalid Cloudflare configuration");
  const base = new URL(baseUrl);
  const local = base.protocol === "http:" && ["127.0.0.1", "[::1]"].includes(base.hostname);
  const allowed = base.protocol === "https:" || local;
  if (!allowed || base.username || base.password || base.search || base.hash)
    throw new Error("Invalid Cloudflare endpoint");
  return {
    async fetchPage(path: string, query?: CloudflareApiPageRequest): Promise<ApiResponse> {
      const { page, perPage, cursor } = query ?? { page: 1 };
      const url = new URL(base);
      url.pathname = base.pathname.replace(/\/$/, "") + path;
      if (query) url.searchParams.set("page", String(page));
      if (perPage !== undefined) url.searchParams.set("per_page", String(perPage));
      if (cursor !== undefined) url.searchParams.set("cursor", cursor);
      let response: Response;
      let text: string;
      try {
        response = await fetchImpl(url, {
          headers: { Authorization: `Bearer ${token}`, Accept: "application/json" },
          redirect: "error",
          signal: AbortSignal.timeout(timeoutMs),
        });
        text = await response.text();
      } catch {
        throw new IncompleteListingError("httpError", { page });
      }
      const { status } = response;
      try {
        return { status, body: JSON.parse(text) };
      } catch {
        if (status >= 200 && status < 300)
          throw new IncompleteListingError("malformedEnvelope", { page });
        return { status, body: null };
      }
    },
  };
}

const id = z.string().min(1);
export const cloudflareAccountSchema = z.object({ id, name: z.string().optional() });
export const cloudflareWorkerScriptSchema = z.object({ id });
export const cloudflareD1DatabaseSchema = z.object({ uuid: id, name: id });
export const cloudflareKvNamespaceSchema = z.object({ id, title: id });
export const cloudflareDurableObjectNamespaceSchema = z.object({
  id,
  name: z.string().optional(),
  script: z.string().optional(),
});
export const cloudflareWorkerVersionSchema = z.object({ id });
const weightSchema = z.object({ version_id: id, percentage: z.number() });
export const cloudflareWorkerDeploymentSchema = z.object({
  id,
  versions: z.array(weightSchema).optional(),
});

interface AccountListingOptions {
  readonly approvedAccountId: string;
  readonly approvedAccountName?: string;
  readonly perPage?: number;
  readonly maxPages?: number;
}
interface InventoryInput extends AccountListingOptions {
  readonly productPin: string;
  readonly workerName?: string;
  readonly pinnedVersionId?: string;
}
interface MutationPolicy extends AccountListingOptions {
  readonly neverTouchNames: readonly string[];
  readonly candidateNames: readonly string[];
}
interface GuardedDeployOptions extends MutationPolicy {
  readonly declaration: Extract<Target, { kind: "staging" }>["deploy"];
  readonly receipt: Receipt;
  readonly productPin: string;
  readonly client: CloudflareApiClient;
}
type DurableNamespace = z.infer<typeof cloudflareDurableObjectNamespaceSchema>;
type KvNamespace = z.infer<typeof cloudflareKvNamespaceSchema>;
type D1Database = z.infer<typeof cloudflareD1DatabaseSchema>;
type RawNamespace = DurableNamespace | KvNamespace | D1Database;
export interface CloudflareStagingInventory {
  readonly complete: true;
  readonly accountVerified: true;
  readonly productPin: string;
  readonly pinnedVersionHealthy: boolean;
  readonly versions: readonly z.infer<typeof cloudflareWorkerVersionSchema>[];
  readonly activeWeights: readonly z.infer<typeof weightSchema>[];
  readonly rawNamespaces: readonly RawNamespace[];
  readonly existingNames: readonly string[];
  readonly workers: readonly z.infer<typeof cloudflareWorkerScriptSchema>[];
  readonly d1Databases: readonly D1Database[];
  readonly kvNamespaces: readonly KvNamespace[];
  readonly durableObjectNamespaces: readonly DurableNamespace[];
}
interface InventoryResult {
  readonly inventory: CloudflareStagingInventory;
  readonly accountsListing: readonly { readonly id: string; readonly name?: string }[];
}

const workerPageSchema = z.strictObject({
  success: z.boolean(),
  errors: z.array(z.unknown()).optional(),
  messages: z.array(z.unknown()).optional(),
  result: z.record(z.string(), z.unknown()),
  result_info: z
    .strictObject({
      page: z.int().positive().optional(),
      per_page: z.int().positive().optional(),
      count: z.int().nonnegative().optional(),
      total_count: z.int().nonnegative().optional(),
      total_pages: z.int().nonnegative().optional(),
      cursor: z.string().nullish(),
      next_cursor: z.string().nullish(),
    })
    .optional(),
});
function checkedBody({ status, body }: ApiResponse, page: number): unknown {
  if (!Number.isInteger(status) || status < 200 || status >= 300)
    throw new IncompleteListingError("httpError", { page, status });
  return body;
}
function parseWorkerPage<TItem>(
  response: ApiResponse,
  page: number,
  key: "items" | "deployments",
  schema: z.ZodType<TItem>,
): TItem[] {
  const envelope = workerPageSchema.safeParse(checkedBody(response, page));
  if (!envelope.success) throw new IncompleteListingError("malformedEnvelope", { page });
  const { success, errors, result, result_info: info } = envelope.data;
  if (!success || errors?.length) throw new IncompleteListingError("apiError", { page });
  const items = z.array(schema).safeParse(result[key]);
  if (!items.success) throw new IncompleteListingError("malformedEnvelope", { page });
  if (info?.page !== undefined && info.page !== page)
    throw new IncompleteListingError("truncatedPages", { page, received: info.page });
  if (info?.count !== undefined && info.count !== items.data.length)
    throw new IncompleteListingError("pageCountMismatch", {
      page,
      expected: info.count,
      actual: items.data.length,
    });
  return items.data;
}
async function fetchWrappedVersionsListing(
  client: CloudflareApiClient,
  path: string,
  perPage: number = 50,
  maxPages: number = 50,
): Promise<CloudflareStagingInventory["versions"]> {
  if (!Number.isSafeInteger(maxPages) || maxPages < 1)
    throw new IncompleteListingError("maxPagesExceeded");
  if (!Number.isSafeInteger(perPage) || perPage < 1)
    throw new IncompleteListingError("malformedEnvelope");
  const collected: z.infer<typeof cloudflareWorkerVersionSchema>[] = [];
  for (let page = 1; ; page++) {
    const response = await client.fetchPage(path, { page, perPage });
    const items = parseWorkerPage(response, page, "items", cloudflareWorkerVersionSchema);
    for (const item of items) collected.push(item);
    // A short or empty page ends the listing even at the request limit.
    if (items.length < perPage) return collected;
    if (page >= maxPages) throw new IncompleteListingError("maxPagesExceeded", { page });
  }
}

async function fetchLatestWorkerDeployment(
  client: CloudflareApiClient,
  path: string,
): Promise<z.infer<typeof cloudflareWorkerDeploymentSchema>> {
  // Older pages describe deployment history and do not affect current traffic.
  const response = await client.fetchPage(path);
  const [latest] = parseWorkerPage(response, 1, "deployments", cloudflareWorkerDeploymentSchema);
  if (!latest) throw new IncompleteListingError("malformedEnvelope", { page: 1 });
  return latest;
}

// Pagination order alone must not look like a namespace change during reconciliation.
function byResourceId(left: RawNamespace, right: RawNamespace): number {
  const a = "uuid" in left ? left.uuid : left.id;
  const b = "uuid" in right ? right.uuid : right.id;
  return a < b ? -1 : a > b ? 1 : 0;
}

type ListResources = <TItem>(path: string, schema: z.ZodType<TItem>) => Promise<readonly TItem[]>;
function createResourceLister(
  client: CloudflareApiClient,
  { perPage, maxPages }: AccountListingOptions,
): ListResources {
  if (perPage !== undefined && (!Number.isSafeInteger(perPage) || perPage < 1))
    throw new IncompleteListingError("malformedEnvelope");
  return function list<TItem>(path: string, schema: z.ZodType<TItem>): Promise<readonly TItem[]> {
    return fetchCompleteCloudflareListing(
      (req): Promise<ApiResponse> =>
        client.fetchPage(path, perPage === undefined ? req : { ...req, perPage }),
      schema,
      { requireResultInfo: true, ...(maxPages === undefined ? {} : { maxPages }) },
    );
  };
}

async function listAccounts(list: ListResources): Promise<InventoryResult["accountsListing"]> {
  const accounts = await list("/accounts", cloudflareAccountSchema);
  return accounts.map(({ id, name }): InventoryResult["accountsListing"][number] =>
    name === undefined ? { id } : { id, name },
  );
}

export function createCloudflareStagingMutationGuard(
  client: CloudflareApiClient,
  input: MutationPolicy,
): StagingDeployMutationGuard {
  const { approvedAccountId, approvedAccountName, neverTouchNames, candidateNames } = input;
  const list = createResourceLister(client, input);
  return {
    approvedAccountId,
    ...(approvedAccountName === undefined ? {} : { approvedAccountName }),
    neverTouchNames,
    candidateNames,
    fetchAccounts: (): Promise<InventoryResult["accountsListing"]> => listAccounts(list),
  };
}

export function createGuardedStagingDeploy(options: GuardedDeployOptions): StagingDeploy {
  return new StagingDeploy(
    options.declaration,
    options.receipt,
    options.productPin,
    createCloudflareStagingMutationGuard(options.client, options),
  );
}

export async function listCloudflareStagingInventory(
  client: CloudflareApiClient,
  input: InventoryInput,
): Promise<InventoryResult> {
  const { perPage, maxPages, approvedAccountId, approvedAccountName, workerName, pinnedVersionId } =
    input;
  const list = createResourceLister(client, input);
  const accounts = await listAccounts(list);
  const account = accounts[0];
  if (
    accounts.length !== 1 ||
    account?.id !== approvedAccountId ||
    (approvedAccountName !== undefined && account.name !== approvedAccountName)
  )
    throw new IncompleteListingError("accountMismatch", { accountCount: accounts.length });
  const root = `/accounts/${encodeURIComponent(approvedAccountId)}`;
  const scripts = `${root}/workers/scripts`;
  const workers = assertCompleteCloudflarePage(
    checkedBody(await client.fetchPage(scripts), 1),
    cloudflareWorkerScriptSchema,
    { requireResultInfo: false },
  );
  const d1Databases = await list(`${root}/d1/database`, cloudflareD1DatabaseSchema);
  const kvNamespaces = await list(`${root}/storage/kv/namespaces`, cloudflareKvNamespaceSchema);
  const durableObjectNamespaces = await list(
    `${root}/workers/durable_objects/namespaces`,
    cloudflareDurableObjectNamespaceSchema,
  );
  const script =
    workerName === undefined ? undefined : `${scripts}/${encodeURIComponent(workerName)}`;
  const versions = script
    ? await fetchWrappedVersionsListing(client, `${script}/versions`, perPage, maxPages)
    : [];
  const latestDeployment = script
    ? await fetchLatestWorkerDeployment(client, `${script}/deployments`)
    : undefined;
  const activeWeights = latestDeployment?.versions ?? [];
  const pinnedVersionHealthy =
    workerName !== undefined &&
    pinnedVersionId !== undefined &&
    activeWeights.filter((weight): boolean => weight.version_id === pinnedVersionId).length === 1 &&
    activeWeights.every(
      (weight): boolean => weight.percentage === (weight.version_id === pinnedVersionId ? 100 : 0),
    );
  const existingNames = new Set(workers.map((worker): string => worker.id));
  for (const database of d1Databases) existingNames.add(database.name);
  for (const namespace of kvNamespaces) existingNames.add(namespace.title);
  for (const namespace of durableObjectNamespaces)
    if (namespace.name !== undefined) existingNames.add(namespace.name);
  return {
    accountsListing: accounts,
    inventory: {
      complete: true,
      accountVerified: true,
      productPin: input.productPin,
      pinnedVersionHealthy,
      versions,
      activeWeights,
      rawNamespaces: [
        ...durableObjectNamespaces.toSorted(byResourceId),
        ...kvNamespaces.toSorted(byResourceId),
        ...d1Databases.toSorted(byResourceId),
      ],
      existingNames: [...existingNames].sort(),
      workers,
      d1Databases,
      kvNamespaces,
      durableObjectNamespaces,
    },
  };
}
interface MutationInput<TResult> extends InventoryInput, MutationPolicy {
  readonly onMutate: (inventory: CloudflareStagingInventory) => Promise<TResult>;
}
export async function executeGuardedStagingMutation<TResult>(
  client: CloudflareApiClient,
  input: MutationInput<TResult>,
): Promise<TResult> {
  const { inventory, accountsListing } = await listCloudflareStagingInventory(client, input);
  return guardStagingMutation({
    ...input,
    accountsListing,
    existingNames: inventory.existingNames,
    onMutate: (): Promise<TResult> => input.onMutate(inventory),
  });
}

function requiredEnv(key: string): string {
  return z.string().trim().min(1).parse(process.env[key]);
}
async function printInventory(): Promise<void> {
  const { values } = parseArgs({
    options: {
      "product-pin": { type: "string" },
      "token-env": { type: "string", default: "CF_API_TOKEN" },
      "approved-account-id-env": { type: "string", default: "CF_STAGING_APPROVED_ACCOUNT_ID" },
      "approved-account-name-env": { type: "string" },
      "worker-name": { type: "string" },
      "pinned-version-id": { type: "string" },
      "base-url": { type: "string" },
      "per-page": { type: "string" },
      "max-pages": { type: "string" },
    },
  });
  const token = requiredEnv(values["token-env"]);
  const approvedAccountId = requiredEnv(values["approved-account-id-env"]);
  const nameEnv = values["approved-account-name-env"];
  const baseUrl = values["base-url"];
  const client = createCloudflareApiClient(baseUrl === undefined ? { token } : { token, baseUrl });
  const pageSize = z.coerce.number().int().min(10).max(100);
  const positive = z.coerce.number().int().positive();
  const { inventory } = await listCloudflareStagingInventory(client, {
    productPin: id.parse(values["product-pin"]),
    approvedAccountId,
    ...(nameEnv === undefined ? {} : { approvedAccountName: requiredEnv(nameEnv) }),
    ...(values["worker-name"] === undefined ? {} : { workerName: id.parse(values["worker-name"]) }),
    ...(values["pinned-version-id"] === undefined
      ? {}
      : { pinnedVersionId: id.parse(values["pinned-version-id"]) }),
    ...(values["per-page"] === undefined ? {} : { perPage: pageSize.parse(values["per-page"]) }),
    ...(values["max-pages"] === undefined ? {} : { maxPages: positive.parse(values["max-pages"]) }),
  });
  const json = JSON.stringify(inventory);
  if (json.includes(token) || json.includes(approvedAccountId)) throw new Error("Unsafe inventory");
  console.log(json);
}
if (import.meta.main) {
  try {
    await printInventory();
  } catch (error: unknown) {
    console.error(error instanceof IncompleteListingError ? error.reason : "Inventory unavailable");
    process.exitCode = 1;
  }
}
