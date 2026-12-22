import { parseArgs } from "node:util";
import { z } from "zod";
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

interface InventoryInput {
  readonly approvedAccountId: string;
  readonly approvedAccountName?: string;
  readonly productPin: string;
  readonly workerName?: string;
  readonly perPage?: number;
  readonly maxPages?: number;
  readonly pinnedVersionId?: string;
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

const wrappedEnvelope = z.looseObject({ result: z.record(z.string(), z.unknown()) });
// Preserve the outer envelope so the shared guard still validates errors and totals.
function unwrapListing(
  body: unknown,
  key: "items" | "deployments",
  { page, perPage }: CloudflareApiPageRequest,
): unknown {
  const envelope = wrappedEnvelope.safeParse(body);
  if (!envelope.success) throw new IncompleteListingError("malformedEnvelope", { page });
  const items = z.array(z.unknown()).safeParse(envelope.data.result[key]);
  if (!items.success) throw new IncompleteListingError("malformedEnvelope", { page });
  if (
    envelope.data.result_info === undefined &&
    perPage !== undefined &&
    items.data.length >= perPage
  )
    throw new IncompleteListingError("truncatedPages", { page });
  return { ...envelope.data, result: items.data };
}

async function fetchSinglePageCloudflareListing<TItem>(
  client: CloudflareApiClient,
  path: string,
  itemSchema: z.ZodType<TItem>,
  wrapper?: "deployments",
): Promise<readonly TItem[]> {
  const { status, body } = await client.fetchPage(path);
  if (!Number.isInteger(status) || status < 200 || status >= 300)
    throw new IncompleteListingError("httpError", { page: 1, status });
  return assertCompleteCloudflarePage(
    wrapper ? unwrapListing(body, wrapper, { page: 1 }) : body,
    itemSchema,
    { requireResultInfo: false },
  );
}

// Pagination order alone must not look like a namespace change during reconciliation.
function byResourceId(left: RawNamespace, right: RawNamespace): number {
  const a = "uuid" in left ? left.uuid : left.id;
  const b = "uuid" in right ? right.uuid : right.id;
  return a < b ? -1 : a > b ? 1 : 0;
}

export async function listCloudflareStagingInventory(
  client: CloudflareApiClient,
  input: InventoryInput,
): Promise<InventoryResult> {
  const { perPage, maxPages, approvedAccountId, approvedAccountName, workerName, pinnedVersionId } =
    input;
  function list<TItem>(
    path: string,
    schema: z.ZodType<TItem>,
    shape: "array" | "items" = "array",
  ): Promise<readonly TItem[]> {
    return fetchCompleteCloudflareListing(
      async (req): Promise<ApiResponse> => {
        const query = perPage === undefined ? req : { ...req, perPage };
        const { status, body } = await client.fetchPage(path, query);
        if (shape === "items" && Number.isInteger(status) && status >= 200 && status < 300)
          return { status, body: unwrapListing(body, "items", query) };
        return { status, body };
      },
      schema,
      { requireResultInfo: shape === "array", ...(maxPages === undefined ? {} : { maxPages }) },
    );
  }
  const accounts = await list("/accounts", cloudflareAccountSchema);
  const account = accounts[0];
  if (
    accounts.length !== 1 ||
    account?.id !== approvedAccountId ||
    (approvedAccountName !== undefined && account.name !== approvedAccountName)
  )
    throw new IncompleteListingError("accountMismatch", { accountCount: accounts.length });
  const root = `/accounts/${encodeURIComponent(approvedAccountId)}`;
  const scripts = `${root}/workers/scripts`;
  const workers = await fetchSinglePageCloudflareListing(
    client,
    scripts,
    cloudflareWorkerScriptSchema,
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
    ? await list(`${script}/versions`, cloudflareWorkerVersionSchema, "items")
    : [];
  const deployments = script
    ? await fetchSinglePageCloudflareListing(
        client,
        `${script}/deployments`,
        cloudflareWorkerDeploymentSchema,
        "deployments",
      )
    : [];
  // The supplied deployment listing is newest first.
  const activeWeights = deployments[0]?.versions ?? [];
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
    accountsListing: [
      account.name === undefined ? { id: account.id } : { id: account.id, name: account.name },
    ],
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
interface MutationInput<TResult> extends InventoryInput {
  readonly neverTouchNames: readonly string[];
  readonly candidateNames: readonly string[];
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
  const positive = z.coerce.number().int().positive();
  const { inventory } = await listCloudflareStagingInventory(client, {
    productPin: id.parse(values["product-pin"]),
    approvedAccountId,
    ...(nameEnv === undefined ? {} : { approvedAccountName: requiredEnv(nameEnv) }),
    ...(values["worker-name"] === undefined ? {} : { workerName: id.parse(values["worker-name"]) }),
    ...(values["pinned-version-id"] === undefined
      ? {}
      : { pinnedVersionId: id.parse(values["pinned-version-id"]) }),
    ...(values["per-page"] === undefined ? {} : { perPage: positive.parse(values["per-page"]) }),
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
