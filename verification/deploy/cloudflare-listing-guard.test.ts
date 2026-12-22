import assert from "node:assert/strict";
import { test, type TestContext } from "node:test";
import { z } from "zod";
import {
  assertCompleteCloudflarePage,
  fetchCompleteCloudflareListing,
  guardStagingMutation,
  IncompleteListingError,
  type IncompleteListingReason,
} from "./cloudflare-listing-guard.ts";

function refuses(reason: IncompleteListingReason): (error: unknown) => boolean {
  return (error: unknown): boolean => {
    assert.ok(error instanceof IncompleteListingError);
    assert.equal(error.reason, reason);
    const diagnostic = JSON.stringify([error.message, error.details]);
    assert.doesNotMatch(diagnostic, /private-/u);
    assert.doesNotMatch(diagnostic, new RegExp(approvedAccount.id, "u"));
    return true;
  };
}

type PageFetcher = Parameters<typeof fetchCompleteCloudflareListing>[0];
type PageRequest = Parameters<PageFetcher>[0];
type ListingResponse = Awaited<ReturnType<PageFetcher>>;

function response(result: unknown, info: unknown, status = 200): ListingResponse {
  return { status, body: { success: true, errors: [], messages: [], result, result_info: info } };
}

test("single page validates and returns parsed items, including an empty listing", (): void => {
  const item = z.string().trim();
  assert.deepEqual(assertCompleteCloudflarePage({ success: true, result: [" one "] }, item), [
    "one",
  ]);
  assert.deepEqual(
    assertCompleteCloudflarePage(
      response([], {
        page: 1,
        total_pages: 0,
        count: 0,
        total_count: 0,
        cursor: null,
        next_cursor: "",
      }).body,
      item,
      { requireResultInfo: true },
    ),
    [],
  );
});

for (const [label, body, reason] of [
  ["API failure", { success: false, result: null }, "apiError"],
  ["API errors", { success: true, result: [], errors: ["private-error"] }, "apiError"],
  ["invalid success flag", { success: 1, result: [] }, "malformedEnvelope"],
  ["unknown field", { success: true, result: [], extra: true }, "malformedEnvelope"],
  ["invalid messages", { success: true, messages: "private-bad", result: [] }, "malformedEnvelope"],
  ["invalid result", response({}, {}).body, "malformedEnvelope"],
  ["invalid item", response(["one", 2], {}).body, "malformedEnvelope"],
  ["negative count", response([], { count: -1 }).body, "malformedEnvelope"],
  ["fractional page", response([], { page: 1.5 }).body, "malformedEnvelope"],
  ["zero page size", response([], { per_page: 0 }).body, "malformedEnvelope"],
  ["unknown pagination", response([], { next: "private-next" }).body, "malformedEnvelope"],
  ["no metadata", { success: true, result: [] }, "missingResultInfo"],
  ["page count", response(["one"], { count: 0 }).body, "pageCountMismatch"],
  ["later page", response([], { page: 2 }).body, "truncatedPages"],
  ["extra pages", response([], { page: 1, total_pages: 2 }).body, "truncatedPages"],
  ["items on zero pages", response(["one"], { total_pages: 0 }).body, "truncatedPages"],
  ["wrong total", response([], { total_count: 1 }).body, "countMismatch"],
  ["cursor", response([], { cursor: "private-token" }).body, "truncatedCursor"],
  ["next cursor", response([], { next_cursor: "private-token" }).body, "truncatedCursor"],
] as const) {
  test(`single page refuses ${label}`, (): void => {
    assert.throws(
      (): readonly string[] =>
        assertCompleteCloudflarePage(body, z.string(), { requireResultInfo: true }),
      refuses(reason),
    );
  });
}

for (const [label, listing, options, reason] of [
  ["full page", response(["a", "b"], { page: 1, per_page: 2, count: 2 }), {}, "truncatedPages"],
  [
    "full page with required metadata",
    response(["a", "b"], { page: 1, per_page: 2, count: 2 }),
    { requireResultInfo: true },
    "truncatedPages",
  ],
  ["empty metadata", response(["a"], {}), { requireResultInfo: true }, "missingResultInfo"],
] as const) {
  test(`single page refuses ${label} without a completeness signal`, (): void => {
    assert.throws(
      (): readonly string[] => assertCompleteCloudflarePage(listing.body, z.string(), options),
      refuses(reason),
    );
  });

  test(`listing refuses ${label} without a completeness signal`, async (): Promise<void> => {
    await assert.rejects(
      fetchCompleteCloudflareListing(
        async (): Promise<ListingResponse> => listing,
        z.string(),
        options,
      ),
      refuses(reason),
    );
  });
}

test("explicit terminal cursors complete a full page without totals", async (): Promise<void> => {
  for (const terminal of [{ cursor: null }, { next_cursor: "" }]) {
    const listing = response(["a"], { per_page: 1, ...terminal });
    const options = { requireResultInfo: true };
    assert.deepEqual(assertCompleteCloudflarePage(listing.body, z.string(), options), ["a"]);
    const items = await fetchCompleteCloudflareListing(
      async (): Promise<ListingResponse> => listing,
      z.string(),
      options,
    );
    assert.deepEqual(items, ["a"]);
  }
});

test("an earlier cursor covers a short final page but cannot certify a full one", async (): Promise<void> => {
  function listWithLastPage(perPage: number): Promise<readonly number[]> {
    return fetchCompleteCloudflareListing(
      async ({ page }: PageRequest): Promise<ListingResponse> =>
        page === 1
          ? response([1], { cursor: "private-next" })
          : response([2], { page, per_page: perPage }),
      z.number(),
      { requireResultInfo: true },
    );
  }
  assert.deepEqual(await listWithLastPage(2), [1, 2]);
  await assert.rejects(listWithLastPage(1), refuses("truncatedPages"));
});

test("total_count alone drives paging through a short final page", async (): Promise<void> => {
  const requests: PageRequest[] = [];
  const result = await fetchCompleteCloudflareListing(
    async (request: PageRequest): Promise<ListingResponse> => {
      requests.push(request);
      return request.page === 1
        ? response([1, 2], { page: 1, per_page: 2, count: 2, total_count: 3 })
        : response([3], { page: 2, per_page: 2, count: 1, total_count: 3 });
    },
    z.number(),
    { requireResultInfo: true, maxPages: 2 },
  );
  assert.deepEqual(requests, [{ page: 1 }, { page: 2 }]);
  assert.deepEqual(result, [1, 2, 3]);
});

for (const [label, second, reason] of [
  ["empty page", [], "countMismatch"],
  ["page limit", [2], "maxPagesExceeded"],
  ["overflow", [2, 3, 4], "countMismatch"],
] as const) {
  test(`total_count alone stops on ${label}`, async (): Promise<void> => {
    const pages: number[] = [];
    await assert.rejects(
      fetchCompleteCloudflareListing(
        async ({ page }: PageRequest): Promise<ListingResponse> => {
          pages.push(page);
          return response(page === 1 ? [1] : second, { page, total_count: 3 });
        },
        z.number(),
        { maxPages: 2 },
      ),
      refuses(reason),
    );
    assert.deepEqual(pages, [1, 2]);
  });
}

test("numbered pages are fetched in order through the inclusive cap", async (): Promise<void> => {
  const requests: PageRequest[] = [];
  const result = await fetchCompleteCloudflareListing(
    async (request: PageRequest): Promise<ListingResponse> => {
      requests.push(request);
      return response([request.page], {
        page: request.page,
        count: 1,
        per_page: 1,
        total_pages: 3,
        total_count: 3,
      });
    },
    z.number(),
    { maxPages: 3, requireResultInfo: true },
  );
  assert.deepEqual(requests, [{ page: 1 }, { page: 2 }, { page: 3 }]);
  assert.deepEqual(result, [1, 2, 3]);
});

test("both cursor fields carry opaque values to the next request until empty", async (): Promise<void> => {
  const requests: PageRequest[] = [];
  const result = await fetchCompleteCloudflareListing(
    async (request: PageRequest): Promise<ListingResponse> => {
      requests.push(request);
      const info = [{ cursor: "a/b" }, { cursor: "", next_cursor: "c+d" }, { next_cursor: null }];
      return response([request.page], info[request.page - 1]);
    },
    z.number(),
  );
  assert.deepEqual(requests, [{ page: 1 }, { page: 2, cursor: "a/b" }, { page: 3, cursor: "c+d" }]);
  assert.deepEqual(result, [1, 2, 3]);
});

for (const [label, second, reason] of [
  ["HTTP failure", response([2], {}, 300), "httpError"],
  ["invalid HTTP status", response([2], {}, Number.NaN), "httpError"],
  ["API failure", { status: 200, body: { success: false, result: [] } }, "apiError"],
  ["bad item", response(["two"], {}), "malformedEnvelope"],
  ["no metadata", { status: 200, body: { success: true, result: [2] } }, "missingResultInfo"],
  ["page count", response([2], { count: 2 }), "pageCountMismatch"],
  ["repeated page", response([2], { page: 1 }), "truncatedPages"],
  ["changed page total", response([2], { total_pages: 1 }), "paginationDrift"],
  ["changed item total", response([2], { total_count: 3 }), "paginationDrift"],
  ["short final page", response([], { page: 2, count: 0 }), "countMismatch"],
  ["cursor past last page", response([2], { page: 2, cursor: "private-token" }), "truncatedCursor"],
] as const) {
  test(`second page refuses ${label} without returning partial data`, async (): Promise<void> => {
    const first = response([1], { page: 1, total_pages: 2, total_count: 2 });
    await assert.rejects(
      fetchCompleteCloudflareListing(
        async ({ page }: PageRequest): Promise<ListingResponse> => (page === 1 ? first : second),
        z.number(),
        { requireResultInfo: true },
      ),
      refuses(reason),
    );
  });
}

test("a missing intermediate total does not end a numbered listing early", async (): Promise<void> => {
  const result = await fetchCompleteCloudflareListing(
    async ({ page }: PageRequest): Promise<ListingResponse> =>
      response([page], page === 1 ? { total_pages: 3, total_count: 3 } : { page }),
    z.number(),
  );
  assert.deepEqual(result, [1, 2, 3]);
});

test("zero pages cannot describe a nonempty listing", async (): Promise<void> => {
  await assert.rejects(
    fetchCompleteCloudflareListing(
      async (): Promise<ListingResponse> => response([1], { total_pages: 0 }),
      z.number(),
    ),
    refuses("truncatedPages"),
  );
});

test("conflicting nonempty cursors cannot identify the next page", async (): Promise<void> => {
  await assert.rejects(
    fetchCompleteCloudflareListing(
      async (): Promise<ListingResponse> =>
        response([], { cursor: "private-a", next_cursor: "private-b" }),
      z.string(),
    ),
    refuses("truncatedCursor"),
  );
});

test("cursor cycles are detected across nonadjacent pages", async (): Promise<void> => {
  const cursors = ["private-a", "private-b", "private-a"];
  await assert.rejects(
    fetchCompleteCloudflareListing(
      async ({ page }: PageRequest): Promise<ListingResponse> =>
        response([], { cursor: cursors[page - 1] }),
      z.string(),
    ),
    refuses("cursorCycle"),
  );
});

test("invalid page caps fail before fetching", async (): Promise<void> => {
  let requests = 0;
  for (const maxPages of [0, -1, 1.5, Number.NaN]) {
    await assert.rejects(
      fetchCompleteCloudflareListing(
        async (): Promise<ListingResponse> => {
          requests += 1;
          return response([], {});
        },
        z.string(),
        { maxPages },
      ),
      refuses("maxPagesExceeded"),
    );
  }
  assert.equal(requests, 0);
});

test("the default budget ends at 50 requests", async (): Promise<void> => {
  let requests = 0;
  await assert.rejects(
    fetchCompleteCloudflareListing(async ({ page }: PageRequest): Promise<ListingResponse> => {
      requests += 1;
      return response([], { page, total_pages: 51 });
    }, z.string()),
    refuses("maxPagesExceeded"),
  );
  assert.equal(requests, 50);
});

const approvedAccount = { id: "00000000000000000000000000000001", name: "private-fixture" };
const policy = {
  approvedAccountId: approvedAccount.id,
  approvedAccountName: approvedAccount.name,
  neverTouchNames: ["private-protected"],
  candidateNames: ["new-worker", "new-database"],
};

test("the approved ID alone suffices when no account name is required", async (context: TestContext): Promise<void> => {
  const onMutate = context.mock.fn(async (): Promise<string> => "created");
  const result = await guardStagingMutation({
    approvedAccountId: approvedAccount.id,
    accountsListing: [approvedAccount],
    existingNames: [],
    neverTouchNames: [],
    candidateNames: ["new-worker"],
    onMutate,
  });
  assert.equal(result, "created");
  assert.equal(onMutate.mock.callCount(), 1);
});

for (const [label, accountsListing] of [
  ["empty", []],
  ["ambiguous", [approvedAccount, approvedAccount]],
  ["wrong ID", [{ ...approvedAccount, id: "00000000000000000000000000000002" }]],
  ["wrong name", [{ ...approvedAccount, name: "private-other" }]],
  ["missing name", [{ id: approvedAccount.id }]],
] as const) {
  test(`mutation refuses ${label} account`, async (context: TestContext): Promise<void> => {
    const onMutate = context.mock.fn(async (): Promise<void> => {});
    await assert.rejects(
      guardStagingMutation({ ...policy, accountsListing, existingNames: [], onMutate }),
      refuses("accountMismatch"),
    );
    assert.equal(onMutate.mock.callCount(), 0);
  });
}

for (const [candidate, reason] of [
  ["private-existing", "nameAlreadyExists"],
  ["private-protected", "neverTouchName"],
] as const) {
  test(`mutation checks every candidate for ${reason}`, async (context: TestContext): Promise<void> => {
    const onMutate = context.mock.fn(async (): Promise<void> => {});
    await assert.rejects(
      guardStagingMutation({
        ...policy,
        accountsListing: [approvedAccount],
        existingNames: ["private-existing"],
        candidateNames: ["safe", candidate],
        onMutate,
      }),
      refuses(reason),
    );
    assert.equal(onMutate.mock.callCount(), 0);
  });
}

const resources = ["Workers", "D1", "DO"] as const;
const sources = ["accounts", ...resources] as const;
type Source = (typeof sources)[number];

async function simulateStaging(
  read: (source: Source) => Promise<ListingResponse>,
  onMutate: () => Promise<string>,
): Promise<string> {
  const limits = { requireResultInfo: true, maxPages: 1 };
  const accountsListing = await fetchCompleteCloudflareListing(
    (): Promise<ListingResponse> => read("accounts"),
    z.object({ id: z.string(), name: z.string() }),
    limits,
  );
  const existingNames: string[] = [];
  for (const source of resources) {
    const listing = await fetchCompleteCloudflareListing(
      (): Promise<ListingResponse> => read(source),
      z.object({ name: z.string() }),
      limits,
    );
    for (const resource of listing) existingNames.push(resource.name);
  }
  return guardStagingMutation({ ...policy, accountsListing, existingNames, onMutate });
}

function inventoryItems(source: Source): readonly unknown[] {
  return source === "accounts" ? [approvedAccount] : [{ name: `existing-${source}` }];
}

function completeListing(source: Source): ListingResponse {
  return response(inventoryItems(source), {
    page: 1,
    total_pages: 1,
    count: 1,
    total_count: 1,
  });
}

test("four complete inventories allow exactly one mutation and return its result", async (context: TestContext): Promise<void> => {
  const seen: Source[] = [];
  async function read(source: Source): Promise<ListingResponse> {
    seen.push(source);
    return completeListing(source);
  }
  const onMutate = context.mock.fn(async (): Promise<string> => "created");
  assert.equal(await simulateStaging(read, onMutate), "created");
  assert.deepEqual(seen, sources);
  assert.equal(onMutate.mock.callCount(), 1);
});

for (const source of sources) {
  for (const [reason, info, status] of [
    ["maxPagesExceeded", { page: 1, total_pages: 2 }, 200],
    ["truncatedCursor", { next_cursor: "private-cursor" }, 200],
    ["countMismatch", { total_pages: 1, total_count: 2 }, 200],
    ["truncatedPages", { page: 1, per_page: 1, count: 1 }, 200],
    ["missingResultInfo", {}, 200],
    ["httpError", {}, 500],
  ] as const) {
    test(`V1.4 stops on ${source} ${reason} before mutation`, async (context: TestContext): Promise<void> => {
      const onMutate = context.mock.fn(async (): Promise<string> => "created");
      const seen: Source[] = [];
      async function read(current: Source): Promise<ListingResponse> {
        seen.push(current);
        if (current !== source) return completeListing(current);
        return response(inventoryItems(source), info, status);
      }
      await assert.rejects(simulateStaging(read, onMutate), refuses(reason));
      assert.deepEqual(seen, sources.slice(0, sources.indexOf(source) + 1));
      assert.equal(onMutate.mock.callCount(), 0);
    });
  }
}
