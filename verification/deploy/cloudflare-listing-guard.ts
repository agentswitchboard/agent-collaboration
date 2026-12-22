import { z } from "zod";

export type IncompleteListingReason =
  | "httpError"
  | "apiError"
  | "malformedEnvelope"
  | "missingResultInfo"
  | "truncatedPages"
  | "paginationDrift"
  | "pageCountMismatch"
  | "countMismatch"
  | "truncatedCursor"
  | "cursorCycle"
  | "maxPagesExceeded"
  | "accountMismatch"
  | "nameAlreadyExists"
  | "neverTouchName";

export class IncompleteListingError extends Error {
  readonly reason: IncompleteListingReason;
  readonly details: Readonly<Record<string, string | number | boolean | null>>;

  constructor(reason: IncompleteListingReason, details: IncompleteListingError["details"] = {}) {
    super(`Cloudflare listing refused: ${reason}`);
    this.name = "IncompleteListingError";
    this.reason = reason;
    this.details = details;
  }
}

const cloudflareResultInfoSchema = z.strictObject({
  page: z.int().positive().optional(),
  per_page: z.int().positive().optional(),
  count: z.int().nonnegative().optional(),
  total_count: z.int().nonnegative().optional(),
  total_pages: z.int().nonnegative().optional(),
  cursor: z.string().nullish(),
  next_cursor: z.string().nullish(),
});

const cloudflareListEnvelopeSchema = z.strictObject({
  success: z.boolean(),
  errors: z.array(z.unknown()).optional(),
  messages: z.array(z.unknown()).optional(),
  result: z.unknown(),
  result_info: cloudflareResultInfoSchema.optional(),
});

interface ListingPage<TItem> {
  readonly items: readonly TItem[];
  readonly info: z.infer<typeof cloudflareResultInfoSchema>;
  readonly nextCursor: string | undefined;
  readonly hasCompletenessSignal: boolean;
}

interface PageOptions {
  readonly requireResultInfo?: boolean;
}

function parseListingPage<TItem>(
  body: unknown,
  itemSchema: z.ZodType<TItem>,
  options: PageOptions & { readonly page: number },
): ListingPage<TItem> {
  const { page } = options;
  const envelope = cloudflareListEnvelopeSchema.safeParse(body);
  if (!envelope.success) throw new IncompleteListingError("malformedEnvelope", { page });
  const { success, errors, result, result_info } = envelope.data;
  if (!success || errors?.length) throw new IncompleteListingError("apiError", { page });
  const items = z.array(itemSchema).safeParse(result);
  if (!items.success) throw new IncompleteListingError("malformedEnvelope", { page });
  if (options.requireResultInfo && result_info === undefined)
    throw new IncompleteListingError("missingResultInfo", { page });

  const info = result_info ?? {};
  if (info.page !== undefined && info.page !== page)
    throw new IncompleteListingError("truncatedPages", { page, received: info.page });
  if (info.count !== undefined && info.count !== items.data.length)
    throw new IncompleteListingError("pageCountMismatch", {
      page,
      expected: info.count,
      actual: items.data.length,
    });
  if (info.cursor && info.next_cursor && info.cursor !== info.next_cursor)
    throw new IncompleteListingError("truncatedCursor", { page });

  // An explicit null or empty cursor ends pagination. An absent key says nothing.
  const hasCursorKey = Object.hasOwn(info, "cursor") || Object.hasOwn(info, "next_cursor");
  return {
    items: items.data,
    info,
    nextCursor: info.next_cursor || info.cursor || undefined,
    hasCompletenessSignal:
      info.total_count !== undefined || info.total_pages !== undefined || hasCursorKey,
  };
}

function checkTotalCount(expected: number | undefined, actual: number): void {
  if (expected !== undefined && expected !== actual)
    throw new IncompleteListingError("countMismatch", { expected, actual });
}

export function assertCompleteCloudflarePage<TItem>(
  envelope: unknown,
  itemSchema: z.ZodType<TItem>,
  options: PageOptions = {},
): readonly TItem[] {
  const parsed = parseListingPage(envelope, itemSchema, { ...options, page: 1 });
  const { items, info, nextCursor } = parsed;
  if (!parsed.hasCompletenessSignal) {
    if (info.per_page !== undefined && items.length >= info.per_page)
      throw new IncompleteListingError("truncatedPages", { page: 1 });
    if (options.requireResultInfo)
      throw new IncompleteListingError("missingResultInfo", { page: 1 });
  }
  if (
    info.total_pages !== undefined &&
    (info.total_pages > 1 || (info.total_pages === 0 && items.length > 0))
  )
    throw new IncompleteListingError("truncatedPages", { totalPages: info.total_pages });
  if (nextCursor) throw new IncompleteListingError("truncatedCursor", { page: 1 });
  checkTotalCount(info.total_count, items.length);
  return items;
}

interface PageRequest {
  readonly page: number;
  readonly cursor?: string;
}

export async function fetchCompleteCloudflareListing<TItem>(
  fetchPage: (request: PageRequest) => Promise<{ status: number; body: unknown }>,
  itemSchema: z.ZodType<TItem>,
  options: PageOptions & { readonly maxPages?: number } = {},
): Promise<readonly TItem[]> {
  const maxPages = options.maxPages ?? 50;
  if (!Number.isSafeInteger(maxPages) || maxPages < 1)
    throw new IncompleteListingError("maxPagesExceeded");

  const collected: TItem[] = [];
  const seenCursors = new Set<string>();
  let totalPages: number | undefined;
  let totalCount: number | undefined;
  let sawCompletenessSignal = false;
  let request: PageRequest = { page: 1 };

  while (true) {
    const { page } = request;
    const { status, body } = await fetchPage(request);
    if (!Number.isInteger(status)) throw new IncompleteListingError("httpError", { page });
    if (status < 200 || status >= 300)
      throw new IncompleteListingError("httpError", { page, status });
    const parsed = parseListingPage(body, itemSchema, { ...options, page });
    const { items, info, nextCursor } = parsed;
    sawCompletenessSignal ||= parsed.hasCompletenessSignal;

    // An omitted total cannot cancel a promise made on an earlier page.
    totalPages ??= info.total_pages;
    totalCount ??= info.total_count;
    if (
      (info.total_pages !== undefined && info.total_pages !== totalPages) ||
      (info.total_count !== undefined && info.total_count !== totalCount)
    )
      throw new IncompleteListingError("paginationDrift", { page });
    const emptyListing = page === 1 && totalPages === 0 && items.length === 0;
    if (totalPages !== undefined && page > totalPages && !emptyListing)
      throw new IncompleteListingError("truncatedPages", { page });
    if (
      totalPages === undefined &&
      totalCount === undefined &&
      !parsed.hasCompletenessSignal &&
      info.per_page !== undefined &&
      items.length >= info.per_page
    )
      throw new IncompleteListingError("truncatedPages", { page });

    for (const item of items) collected.push(item);
    if (totalCount !== undefined && collected.length > totalCount)
      checkTotalCount(totalCount, collected.length);
    if (nextCursor) {
      if (seenCursors.has(nextCursor)) throw new IncompleteListingError("cursorCycle", { page });
      if (page >= maxPages || (totalPages !== undefined && page >= totalPages))
        throw new IncompleteListingError("truncatedCursor", { page });
      seenCursors.add(nextCursor);
      request = { page: page + 1, cursor: nextCursor };
      continue;
    }

    const moreItems = totalCount !== undefined && collected.length < totalCount && items.length > 0;
    const morePages = totalPages !== undefined ? page < totalPages : moreItems;
    if (!morePages) {
      if (options.requireResultInfo && !sawCompletenessSignal)
        throw new IncompleteListingError("missingResultInfo", { page });
      checkTotalCount(totalCount, collected.length);
      return collected;
    }
    if (page >= maxPages) throw new IncompleteListingError("maxPagesExceeded", { page });
    request = { page: page + 1 };
  }
}

interface StagingMutation<TResult> {
  readonly approvedAccountId: string;
  readonly approvedAccountName?: string;
  readonly accountsListing: readonly { id: string; name?: string }[];
  readonly existingNames: readonly string[];
  readonly neverTouchNames: readonly string[];
  readonly candidateNames: readonly string[];
  readonly onMutate: () => Promise<TResult>;
}

export async function guardStagingMutation<TResult>(
  input: StagingMutation<TResult>,
): Promise<TResult> {
  const { accountsListing, approvedAccountId, approvedAccountName } = input;
  const account = accountsListing[0];
  if (
    accountsListing.length !== 1 ||
    account?.id !== approvedAccountId ||
    (approvedAccountName !== undefined && account.name !== approvedAccountName)
  )
    throw new IncompleteListingError("accountMismatch", { accountCount: accountsListing.length });

  const existing = new Set(input.existingNames);
  const protectedNames = new Set(input.neverTouchNames);
  for (const name of input.candidateNames) {
    if (protectedNames.has(name)) throw new IncompleteListingError("neverTouchName");
    if (existing.has(name)) throw new IncompleteListingError("nameAlreadyExists");
  }
  return input.onMutate();
}
