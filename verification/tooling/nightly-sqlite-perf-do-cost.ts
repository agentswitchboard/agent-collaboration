import { readFileSync, readdirSync } from "node:fs";
import { performance } from "node:perf_hooks";
import { DatabaseSync } from "node:sqlite";
import { parseArgs } from "node:util";
import type { Miniflare } from "miniflare";
import { z } from "zod";

const root = new URL("../../", import.meta.url);
const page = 10;
const pruneLimit = 64;
const reader = "019a0000-0000-7000-8000-000000000001";
const author = "019a0000-0000-7000-8000-000000000002";
const thread = "019a0000-0000-7000-8001-000000000001";
const project = "019a0000-0000-7000-8002-000000000001";
const deliverable = "019a0000-0000-7000-8003-000000000001";
const cutoff = "2026-01-02T00:00:00Z";
const admission = "SELECT 1 FROM threads WHERE id = ? AND archived = 0 LIMIT 1";
const posts =
  "SELECT post_id, author, body, addressees, created_at FROM workspace_posts WHERE thread_id = ? ORDER BY post_id DESC LIMIT ?";
const prune = `DELETE FROM workspace_request_log WHERE rowid IN (
 SELECT rowid FROM workspace_request_log WHERE created_at <= ? ORDER BY created_at ASC LIMIT ${pruneLimit})`;
const core = "crates/collaboration-central-core/src/";
const board = core + "person_link_admission/";
const optionsSchema = z
  .object({
    rows: z.coerce
      .number()
      .int()
      .min(page + 1),
    smallRows: z.coerce
      .number()
      .int()
      .min(page + 1),
    skipWorkerd: z.boolean(),
  })
  .refine(({ rows, smallRows }) => rows > smallRows, "rows must exceed small-rows");
type Options = z.infer<typeof optionsSchema>;
type StoreName = "central" | "workspace" | "kek_ledger";
type Args = readonly (string | number)[];
const counters = z.object({ rowsRead: z.int().nonnegative(), rowsWritten: z.int().nonnegative() });
const measurement = counters.extend({
  plan: z.array(z.string()).nonempty(),
  rowCount: z.int().nonnegative(),
  elapsedMs: z.number().nonnegative(),
});
type Measurement = z.infer<typeof measurement>;
interface Result extends Omit<Measurement, "rowsRead"> {
  readonly rowsRead: number | null;
}
interface Store {
  exec(sql: string): Promise<void>;
  probe(sql: string, args: Args): Promise<Result>;
}
interface Query {
  readonly name: string;
  readonly sql: string;
  readonly args: Args;
  readonly seeks: readonly string[];
  readonly scans?: Readonly<Record<string, string>>;
  readonly expected?: number;
}
interface CheckedResult extends Result {
  readonly allowedScans: Readonly<Record<string, string>>;
}
interface Sample {
  readonly rows: number;
  readonly migrations: Record<StoreName, string[]>;
  readonly probes: Record<string, CheckedResult>;
  readonly board_inbox_indexed_probe:
    | "measured"
    | "pending_migration_0004_workspace_post_addressees";
}
interface Timing {
  readonly plan: readonly string[];
  readonly lookups: number;
  readonly elapsedMs: number;
}
interface SizeReceipt {
  readonly rows: number;
  readonly state_5: Timing;
  readonly native: Sample;
  readonly workerd?: Sample;
}
interface Receipt {
  readonly violations: readonly string[];
  readonly samples: readonly SizeReceipt[];
  readonly lookupLatencyRatio: number;
  readonly lookupBudgetMs: number;
  readonly rowsReadRatios: Readonly<Record<string, number>>;
}

function source(path: string): string {
  return readFileSync(new URL(path, root), "utf8").trim();
}

export function assertScalingWithinBudget(small: number, large: number): number {
  if (
    !Number.isFinite(small) ||
    !Number.isFinite(large) ||
    small <= 0 ||
    large <= 0 ||
    large >= 2 * small
  )
    throw new Error(`Scaling budget failed: ${small} -> ${large}, expected positive work below 2x`);
  return large / small;
}

export function assertQueryPlanHasNoForbiddenScan(
  plan: readonly string[],
  allowed: Readonly<Record<string, string>> = {},
): void {
  if (plan.length === 0) throw new Error("No query plan");
  for (const raw of plan) {
    const step = raw.trim();
    if (!/^SCAN\b/i.test(step)) continue;
    const normalized = step
      .replace(/\(subquery-\d+\)/, "(subquery)")
      .replace(/ VIRTUAL TABLE INDEX \d+:.*$/, " VIRTUAL TABLE");
    if (!Object.hasOwn(allowed, normalized) || !allowed[normalized])
      throw new Error(`Unexplained ${step}`);
  }
}

function nativeStore(db: DatabaseSync): Store {
  return {
    async exec(sql: string): Promise<void> {
      db.exec(sql);
    },
    async probe(sql: string, args: Args): Promise<Result> {
      // Node treats numbered SQLite parameters as named parameters.
      const named = sql.includes("?1")
        ? Object.fromEntries(args.map((value, index) => [`?${index + 1}`, value]))
        : undefined;
      const explain = db.prepare("EXPLAIN QUERY PLAN " + sql);
      const plan = (named ? explain.all(named) : explain.all(...args)).map((row): string =>
        z.string().parse(row.detail),
      );
      const statement = db.prepare(sql);
      const start = performance.now();
      if (statement.columns().length > 0) {
        const data = named ? statement.all(named) : statement.all(...args);
        return {
          rowCount: data.length,
          rowsWritten: 0,
          plan,
          rowsRead: null,
          elapsedMs: performance.now() - start,
        };
      }
      const done = named ? statement.run(named) : statement.run(...args);
      return {
        rowCount: 0,
        rowsWritten: Number(done.changes),
        plan,
        rowsRead: null,
        elapsedMs: performance.now() - start,
      };
    },
  };
}

async function workerStore(runtime: Miniflare, name: string): Promise<Store> {
  const namespace: unknown = await runtime.getDurableObjectNamespace("DB", "probe");
  if (
    !namespace ||
    typeof namespace !== "object" ||
    !("idFromName" in namespace) ||
    typeof namespace.idFromName !== "function" ||
    !("get" in namespace) ||
    typeof namespace.get !== "function"
  )
    throw new Error("Missing Durable Object namespace");
  const stub: unknown = namespace.get(namespace.idFromName(name));
  if (!stub || typeof stub !== "object" || !("fetch" in stub) || typeof stub.fetch !== "function")
    throw new Error("Missing Durable Object stub");
  const send = stub.fetch.bind(stub);
  async function request(path: "exec" | "probe", sql: string, args: Args): Promise<unknown> {
    const response: unknown = await send("https://probe.invalid/" + path, {
      method: "POST",
      body: JSON.stringify({ sql, args }),
    });
    if (
      !response ||
      typeof response !== "object" ||
      !("status" in response) ||
      response.status !== 200 ||
      !("json" in response) ||
      typeof response.json !== "function"
    )
      throw new Error(`${name} ${path} failed`);
    return response.json();
  }
  return {
    async exec(sql: string): Promise<void> {
      counters.parse(await request("exec", sql, []));
    },
    async probe(sql: string, args: Args): Promise<Measurement> {
      return measurement.parse(await request("probe", sql, args));
    },
  };
}

async function startWorker(): Promise<Miniflare> {
  const { Miniflare, convertV4MiniflareOptions } = await import("miniflare");
  return new Miniflare(
    convertV4MiniflareOptions({
      host: "127.0.0.1",
      port: 0,
      cf: false,
      workers: [
        {
          name: "probe",
          compatibilityDate: "2026-08-21",
          script: source("verification/tooling/nightly-do-sqlite-probe-worker.mjs"),
          modules: true,
          durableObjects: { DB: { className: "DoSqliteCostProbe", useSQLite: true } },
          outboundService: (): never => {
            throw new Error("Unexpected outbound request");
          },
        },
      ],
    }),
  );
}

async function migrate(store: Store, name: StoreName): Promise<string[]> {
  const dir = `crates/fleet-storage-schema/migrations/${name}/`;
  const files = readdirSync(new URL(dir, root))
    .filter((f) => f.endsWith(".sql"))
    .sort();
  if (!files.length) throw new Error("No migrations for " + name);
  for (const file of files) {
    try {
      await store.exec(source(dir + file));
    } catch (cause) {
      throw new Error("Migration failed: " + dir + file, { cause });
    }
  }
  return files;
}

function measureAdmission(rows: number): Timing {
  const db = new DatabaseSync(":memory:");
  try {
    db.exec(`CREATE TABLE threads (id TEXT PRIMARY KEY, archived INTEGER, rollout_path TEXT,
    cwd TEXT, model_provider TEXT, model TEXT, reasoning_effort TEXT, source TEXT,
    thread_source TEXT, git_branch TEXT, git_origin_url TEXT, name TEXT, title TEXT,
    preview TEXT, first_user_message TEXT, created_at_ms INTEGER, updated_at_ms INTEGER);
    CREATE INDEX idx_threads_created_at_ms ON threads(created_at_ms DESC,id DESC);
    ${sequence(rows)} INSERT INTO threads (id,archived,created_at_ms)
       SELECT printf('019a0000-0000-7000-8000-%012x',n),0,n FROM seq;`);
    const id = "019a0000-0000-7000-8000-" + rows.toString(16).padStart(12, "0");
    if (
      !source("crates/codex-native-integration/src/stored_thread_catalog.rs").includes(
        `const ACTIVE_THREAD_SQL: &str = "${admission}"`,
      )
    )
      throw new Error("Check the active-thread probe against the current catalog SQL");
    const plan = db
      .prepare("EXPLAIN QUERY PLAN " + admission)
      .all(id)
      .map((r): string => z.string().parse(r.detail));
    assertQueryPlanHasNoForbiddenScan(plan);
    if (
      !plan.some(
        (step) => step.startsWith("SEARCH threads USING INDEX ") && step.includes("(id=?)"),
      )
    )
      throw new Error("No active thread seek");
    const lookup = db.prepare(admission);
    if (!lookup.get(id) || lookup.get("missing")) throw new Error("Incorrect thread lookup");
    // Median of five warmed batches reduces scheduler noise without hiding scans.
    const lookups = 200;
    const samples = Array.from({ length: 5 }, (): number => {
      const start = performance.now();
      for (let n = 0; n < lookups; n++) if (!lookup.get(id)) throw new Error("Lost active thread");
      return performance.now() - start;
    }).sort((a, b) => a - b);
    return { plan, lookups, elapsedMs: z.number().positive().parse(samples[2]) };
  } finally {
    db.close();
  }
}

function sequence(rows: number): string {
  return `WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM seq WHERE n<${rows})`;
}

function centralQueries(): Query[] {
  const ids = JSON.stringify([reader]);
  const pairs = JSON.stringify([[reader, author]]);
  const json = { "SCAN json_each VIRTUAL TABLE": "One supplied lookup key" };
  const requested = { ...json, "SCAN r": "Distinct keys from the one-element request" };
  const login = "crates/fleet-machine-login/src/queries/";
  const mail = "crates/fleet-mail/src/queries/";
  return [
    {
      name: "display_actor_records",
      sql: source("crates/fleet-workspace-access/src/display_actor_records.sql"),
      args: [ids],
      scans: requested,
      seeks: ["SEARCH a ", "SEARCH s ", "SEARCH p "],
    },
    {
      name: "sessions_by_ids",
      sql: source("crates/fleet-actor-identity/src/queries/sessions_by_ids.sql"),
      args: [ids],
      scans: json,
      seeks: ["SEARCH s ", "SEARCH d "],
    },
    {
      name: "session_enrollments",
      sql: source(login + "read_session_enrollments_batch.sql"),
      args: [pairs],
      scans: requested,
      seeks: ["SEARCH a ", "SEARCH m "],
    },
    {
      name: "workspace_standings",
      sql: source(login + "read_session_workspace_standings_batch.sql"),
      args: [pairs],
      scans: requested,
      seeks: ["SEARCH w ", "SEARCH a "],
    },
    {
      name: "queued_notices",
      sql: source(mail + "read_queued_notices_by_threads.sql"),
      args: [reader, ids],
      scans: json,
      seeks: ["SEARCH m ", "mail_notice_items_by_thread"],
    },
    {
      name: "queued_by_recipient",
      sql: source(mail + "read_queued_notices_by_threads_and_recipients.sql"),
      args: [reader, ids, ids],
      scans: json,
      seeks: ["SEARCH m ", "mail_notice_items_by_thread"],
    },
  ];
}

function workspaceQueries(rows: number): Query[] {
  const seats = { "SCAN m": "Seats for one indexed thread" };
  const pending = "Intermediate rows from the limited change page";
  return [
    {
      name: "threads_by_activity",
      sql: source(board + "list_threads_first_page.sql"),
      args: [page],
      seeks: ["SCAN t USING INDEX threads_by_activity"],
      expected: page,
      scans: {
        ...seats,
        "SCAN t USING INDEX threads_by_activity": "First page in index order, stops at LIMIT",
      },
    },
    {
      name: "threads_after_cursor",
      sql: source(board + "list_threads_after_cursor.sql"),
      args: [rows, thread, page],
      seeks: ["SEARCH t USING INDEX threads_by_activity"],
      scans: seats,
      expected: page,
    },
    {
      name: "drain",
      sql: source(core + "workspace_sql/drain.sql"),
      args: [0, page],
      expected: 2 * page + 2,
      seeks: [
        "changes_position",
        "SEARCH wp ",
        "SEARCH t ",
        "project_roles_one_active",
        "deliverable_roles_one_active",
      ],
      scans: {
        "SCAN c": pending,
        "SCAN pending": pending,
        "SCAN selected_threads": pending,
        "SCAN sp": pending,
        "SCAN je VIRTUAL TABLE": "Addresses on just the selected posts",
        "SCAN apr": pending,
        "SCAN adr": pending,
        "SCAN (subquery)": pending,
      },
    },
    {
      name: "posts_by_thread",
      sql: posts,
      args: [thread, page],
      seeks: ["SEARCH workspace_posts USING INDEX posts_by_thread"],
      expected: page,
    },
    {
      name: "prune",
      sql: prune,
      args: [cutoff],
      seeks: [
        "SEARCH workspace_request_log USING INTEGER PRIMARY KEY",
        "USING COVERING INDEX request_log_age",
      ],
      expected: 0,
    },
  ];
}

async function seedWorkspace(store: Store, rows: number): Promise<void> {
  const time = "'2026-01-01T00:00:00Z'";
  await store.exec(`INSERT INTO workspace_areas VALUES ('${reader}','area','fixture','open',${time},${time},1);
 ${sequence(rows)}
 INSERT INTO workspace_threads(thread_id,area_id,title,creator,state,created_at,updated_at,created_position,last_activity_at_ms)
 SELECT printf('019a0000-0000-7000-8001-%012x',n),'${reader}','thread','${author}','open',${time},${time},n,n FROM seq;
 ${sequence(rows)}
 INSERT INTO workspace_posts SELECT printf('01990000-0000-7000-8004-%012x',n),'${thread}','${author}','post',
   json_array(json_object('kind','actor','actorIdentityId','${author}')),${time},${time},n FROM seq;
 ${sequence(rows)}
 INSERT INTO workspace_changes (change_id, position, change_kind, item_kind, item_id, thread_id, actor, created_at, updated_at)
 SELECT printf('01990000-0000-7000-8007-%012x',n), n, 'posted', 'post',
        printf('01990000-0000-7000-8004-%012x',n), '${thread}', '${author}', ${time}, ${time} FROM seq;
 ${sequence(rows)}
 INSERT INTO workspace_request_log SELECT printf('019a0000-0000-7000-8005-%012x',n),'${author}','digest','{}',${time},${time} FROM seq;`);
}

async function seedInbox(store: Store, rows: number): Promise<void> {
  await store.exec(`INSERT INTO workspace_projects VALUES ('${project}','${reader}','P','D','open','t','t',1);
 INSERT INTO workspace_deliverables VALUES ('${deliverable}','${project}','D','t','t',1);
 INSERT INTO workspace_project_roles VALUES ('019a0000-0000-7000-8000-000000000003','${project}','advisor','${reader}','t',NULL,'t','t',1);
 INSERT INTO workspace_deliverable_roles VALUES ('019a0000-0000-7000-8000-000000000004','${deliverable}','reviewer','${reader}','t',NULL,'t','t',1);
 ${sequence(rows)}, targets(roles) AS (SELECT json_array(
     json_object('kind','projectRole','projectId','${project}','role','advisor'),
     json_object('kind','deliverableRole','deliverableId','${deliverable}','role','reviewer')))
 INSERT INTO workspace_posts SELECT printf('019a0000-0000-7000-8004-%012x',n),
   '${thread}','${author}','role post',
   CASE WHEN n%4=0 THEN json_insert(roles,'$[#]',json_object('kind','actor','actorIdentityId','${reader}'))
        ELSE roles END,'2026-01-01T00:00:00Z','t',n+${rows} FROM seq CROSS JOIN targets;
 INSERT INTO workspace_post_addressees
 SELECT printf('019a0000-0000-7000-8006-%012x',p.created_position*3+j.key),p.post_id,
   j.value->>'kind',coalesce(j.value->>'actorIdentityId',j.value->>'projectId',j.value->>'deliverableId'),
   coalesce(j.value->>'role',''),'t','t'
 FROM workspace_posts p,json_each(p.addressees) j;`);
}

// A fixture for this branch's unit tests. Once the migration exists, the
// benchmark must exercise the statement that the Rust inbox actually ships.
function syntheticInbox(after: boolean): string {
  const limit = after ? "?3" : "?2";
  const seek = (
    alias: string,
    range: string,
  ): string => `(SELECT a.post_id FROM workspace_post_addressees a
  CROSS JOIN workspace_posts p ON p.post_id=a.post_id
  WHERE a.target_kind=${alias}.target_kind AND a.target_id=${alias}.target_id
    AND a.target_role=${alias}.target_role AND p.author<>?1 ${range}
  ORDER BY a.post_id DESC LIMIT 1)`;
  return `WITH RECURSIVE active_targets(target_kind,target_id,target_role) AS (
 SELECT 'actor',?1,'' UNION SELECT 'projectRole',r.project_id,r.role FROM workspace_project_roles r
 WHERE r.holder=?1 AND r.ended_at IS NULL UNION SELECT 'deliverableRole',r.deliverable_id,r.role
 FROM workspace_deliverable_roles r WHERE r.holder=?1 AND r.ended_at IS NULL),
 target_walks(target_kind,target_id,target_role,post_id,remaining) AS (
 SELECT t.*, ${seek("t", after ? "AND a.post_id<?2" : "")},${limit}-1 FROM active_targets t WHERE ${limit}>0
 UNION ALL SELECT w.target_kind,w.target_id,w.target_role,
 ${seek("w", "AND a.post_id<w.post_id")},w.remaining-1
 FROM target_walks w WHERE w.post_id IS NOT NULL AND w.remaining>0),
 candidate_posts AS (SELECT DISTINCT post_id FROM target_walks WHERE post_id IS NOT NULL)
 SELECT p.post_id,p.body FROM candidate_posts c CROSS JOIN workspace_posts p ON p.post_id=c.post_id
 ORDER BY p.post_id DESC LIMIT ${limit}`;
}

function shippedInbox(after: boolean): string {
  const rust = source(board + "board_inbox.rs");
  const macro = rust.match(/macro_rules! inbox_page[\s\S]*?concat!\(([\s\S]*?)\n\s*\)\s*\};/u)?.[1];
  const name = after ? "INBOX_AFTER_CURSOR_SQL" : "INBOX_FIRST_PAGE_SQL";
  const call = rust.match(
    new RegExp(`const ${name}: &str = inbox_page!\\("([^"]*)", "([^"]*)"\\)`),
  );
  if (!macro || !call) throw new Error("Update inbox SQL extraction for " + name);
  // Accept only concat! of literal strings and the two known substitutions.
  const tokens = /\s*(?:r#"([\s\S]*?)"#|"([^"\\]*)"|(\$predicate|\$limit))\s*,?/uy;
  let sql = "";
  while (tokens.lastIndex < macro.length) {
    const token = tokens.exec(macro);
    if (!token) throw new Error("Unsupported inbox SQL token");
    sql += token[1] ?? token[2] ?? (token[3] === "$predicate" ? call[1] : call[2]);
  }
  return sql;
}

function checkWalks(plan: readonly string[], cursor: boolean): void {
  const walks = plan.flatMap((step, i) =>
    step.startsWith("SEARCH a USING COVERING INDEX post_addressees_by_target") ? [i] : [],
  );
  if (walks.length !== 2) throw new Error("Expected setup and recursive inbox seeks");
  for (const index of walks) {
    if (
      !plan[index - 1]?.startsWith("CORRELATED SCALAR SUBQUERY") ||
      !plan[index]?.includes("target_kind=? AND target_id=? AND target_role=?") ||
      ((cursor || index === walks[1]) && !plan[index]?.includes("post_id<?")) ||
      !plan[index + 1]?.includes(
        "SEARCH p USING INDEX sqlite_autoindex_workspace_posts_1 (post_id=?)",
      ) ||
      plan[index + 2]?.includes("TEMP B-TREE")
    )
      throw new Error("Inbox walk scans or sorts before LIMIT");
  }
}

async function checkQuery(store: Store, query: Query): Promise<CheckedResult> {
  const { name, sql, args, seeks, scans = {}, expected } = query;
  const result = await store.probe(sql, args);
  try {
    assertQueryPlanHasNoForbiddenScan(result.plan, scans);
    for (const seek of seeks)
      if (!result.plan.some((line) => line.includes(seek))) throw new Error("Missing " + seek);
    if (expected !== undefined && result.rowCount !== expected)
      throw new Error(`Expected ${expected} rows, received ${result.rowCount}`);
    const inbox = name.startsWith("board_inbox");
    if (inbox) checkWalks(result.plan, name === "board_inbox_cursor");

    if (result.rowsRead === 0 && (expected ?? 0) > 0) throw new Error("Missing read count");
    if (name === "prune" && result.plan.some((step) => step.includes("TEMP B-TREE")))
      throw new Error("Prune must follow index order");
    return { ...result, allowedScans: scans };
  } catch (cause) {
    throw new Error(`${name}: ${String(cause)} ${JSON.stringify(result)}`, { cause });
  }
}

async function inboxPages(
  store: Store,
  rows: number,
  synthetic: boolean,
): Promise<{ first: CheckedResult; cursor: CheckedResult }> {
  const before = "019a0000-0000-7000-8004-" + rows.toString(16).padStart(12, "0");
  const sql = synthetic ? syntheticInbox : shippedInbox;
  const scans = {
    "SCAN CONSTANT ROW": "Single reader",
    "SCAN t": "Distinct active targets",
    "SCAN w": "Recursive work queue",
    "SCAN target_walks": "At most one page per target",
    "SCAN c": "Deduplicated candidates",
    "SCAN (subquery)": "Final page or malformed mark sentinel",
  };
  const seeks = [
    "project_roles_active_by_holder",
    "deliverable_roles_active_by_holder",
    "RECURSIVE STEP",
  ];
  const first = await checkQuery(store, {
    name: "board_inbox",
    sql: sql(false),
    args: [reader, page],
    seeks,
    scans,
    expected: page,
  });
  const cursor = await checkQuery(store, {
    name: "board_inbox_cursor",
    sql: sql(true),
    args: [reader, before, page],
    seeks,
    scans,
    expected: page,
  });
  return { first, cursor };
}

async function indexedTableExists(store: Store): Promise<boolean> {
  const result = await store.probe(
    "SELECT 1 FROM sqlite_schema WHERE type='table' AND name='workspace_post_addressees'",
    [],
  );
  return result.rowCount === 1;
}

export async function runBoardInboxProbeOnSyntheticSchema(
  rows: number,
): Promise<{ first: CheckedResult; cursor: CheckedResult }> {
  z.int()
    .min(page + 1)
    .parse(rows);
  const db = new DatabaseSync(":memory:");
  try {
    const store = nativeStore(db);
    await migrate(store, "workspace");
    const synthetic = !(await indexedTableExists(store));
    if (synthetic)
      db.exec(`CREATE TABLE workspace_post_addressees(
      post_addressee_id TEXT PRIMARY KEY,post_id TEXT NOT NULL REFERENCES workspace_posts(post_id),
      target_kind TEXT NOT NULL,target_id TEXT NOT NULL,target_role TEXT NOT NULL,
      created_at TEXT NOT NULL,updated_at TEXT NOT NULL);
      CREATE UNIQUE INDEX post_addressees_by_target ON workspace_post_addressees(target_kind,target_id,target_role,post_id DESC);
      CREATE INDEX project_roles_active_by_holder ON workspace_project_roles(holder,project_id,role) WHERE ended_at IS NULL;
      CREATE INDEX deliverable_roles_active_by_holder ON workspace_deliverable_roles(holder,deliverable_id,role) WHERE ended_at IS NULL;`);
    await seedWorkspace(store, rows);
    await seedInbox(store, rows);
    return await inboxPages(store, rows, synthetic);
  } finally {
    db.close();
  }
}

async function measureStores(rows: number, runtime?: Miniflare): Promise<Sample> {
  const probes: Record<string, CheckedResult> = {};
  const migrations: Record<StoreName, string[]> = { central: [], workspace: [], kek_ledger: [] };
  let indexed = false;
  for (const name of ["central", "kek_ledger", "workspace"] as const) {
    const db = runtime ? undefined : new DatabaseSync(":memory:");
    try {
      let store: Store;
      if (runtime) store = await workerStore(runtime, name + "-" + rows);
      else if (db) store = nativeStore(db);
      else throw new Error("Missing SQLite host");
      migrations[name] = await migrate(store, name);
      if (name === "kek_ledger") {
        await store.exec(
          `INSERT INTO organization_roster VALUES ('${reader}','2026-01-01T00:00:00Z','2026-01-01T00:00:00Z')`,
        );
        probes.roster = await checkQuery(store, {
          name: "roster",
          sql: "SELECT created_at FROM organization_roster WHERE id=?",
          args: [reader],
          expected: 1,
          seeks: ["SEARCH organization_roster USING INDEX"],
        });
        continue;
      }
      if (name === "workspace") {
        await seedWorkspace(store, rows);
        indexed = await indexedTableExists(store);
        if (indexed) {
          await seedInbox(store, rows);
          const { first, cursor } = await inboxPages(store, rows, false);
          probes.board_inbox = first;
          probes.board_inbox_cursor = cursor;
        } else if (
          migrations.workspace.some((file) => file.startsWith("0004_workspace_post_addressees"))
        ) {
          throw new Error("Migration 0004 did not install the inbox index");
        }
      }
      const queries = name === "central" ? centralQueries() : workspaceQueries(rows);
      for (const query of queries) probes[query.name] = await checkQuery(store, query);
      if (name === "workspace") {
        const removed = Math.min(rows, pruneLimit);
        const counts = await store.probe(
          "SELECT 1 WHERE (SELECT count(*) FROM workspace_posts)=? AND (SELECT count(*) FROM workspace_request_log)=?",
          [indexed ? 2 * rows : rows, rows - removed],
        );
        if (counts.rowCount !== 1 || (probes.prune?.rowsWritten ?? 0) < removed)
          throw new Error("Incorrect seed or prune count");
      }
    } finally {
      db?.close();
    }
  }
  return {
    rows,
    migrations,
    probes,
    board_inbox_indexed_probe: indexed
      ? "measured"
      : "pending_migration_0004_workspace_post_addressees",
  };
}

function readRatios(small?: Sample, large?: Sample): Record<string, number> {
  const ratios: Record<string, number> = {};
  if (!small || !large) return ratios;
  for (const [name, result] of Object.entries(large.probes)) {
    const baseline = small.probes[name]?.rowsRead ?? 0;
    const measured = result.rowsRead ?? 0;
    try {
      ratios[name] = assertScalingWithinBudget(baseline, measured);
    } catch (cause) {
      throw new Error(`${name}: ${String(cause)}`, { cause });
    }
  }
  return ratios;
}

export function assertRowBudget(name: string, rowsRead: number, rowsWritten: number): void {
  const readLimit = name === "prune" ? 320 : name.startsWith("board_inbox") ? 400 : 250;
  const writeLimit = name === "prune" ? 256 : 0;
  if (rowsRead > readLimit || rowsWritten > writeLimit) {
    throw new Error(
      `${name}: read ${rowsRead} (limit ${readLimit}), wrote ${rowsWritten} (limit ${writeLimit})`,
    );
  }
}

export async function runBenchmarks(input: Options): Promise<Receipt> {
  const options = optionsSchema.parse(input);
  const runtime = options.skipWorkerd ? undefined : await startWorker();
  try {
    const measure = async (rows: number): Promise<SizeReceipt> => {
      const state_5 = measureAdmission(rows);
      const native = await measureStores(rows);
      if (!runtime) return { rows, state_5, native };
      const workerd = await measureStores(rows, runtime);
      if (native.board_inbox_indexed_probe !== workerd.board_inbox_indexed_probe)
        throw new Error("Migration mismatch");
      return { rows, state_5, native, workerd };
    };
    const small = await measure(options.smallRows);
    const large = await measure(options.rows);
    const lookupLatencyRatio = large.state_5.elapsedMs / small.state_5.elapsedMs;
    // A 200-lookup batch can finish in a fraction of one millisecond.
    const lookupBudgetMs = Math.max(2, 2 * small.state_5.elapsedMs);
    const violations: string[] = [];
    if (large.state_5.elapsedMs >= lookupBudgetMs)
      violations.push("Active-thread latency exceeded its budget");
    for (const sample of [small, large]) {
      for (const [name, result] of Object.entries(sample.workerd?.probes ?? {})) {
        if (result.rowsRead === null) throw new Error("Missing workerd rowsRead for " + name);
        try {
          assertRowBudget(name, result.rowsRead, result.rowsWritten);
        } catch (error) {
          violations.push(`At ${sample.rows} rows: ${String(error)}`);
        }
      }
    }
    return {
      violations,
      lookupBudgetMs,
      samples: [small, large],
      lookupLatencyRatio,
      rowsReadRatios: readRatios(small.workerd, large.workerd),
    };
  } finally {
    await runtime?.dispose();
  }
}

async function main(): Promise<void> {
  const { values } = parseArgs({
    options: {
      rows: { type: "string", default: "50000" },
      "small-rows": { type: "string", default: "100" },
      "skip-workerd": { type: "boolean", default: false },
      json: { type: "boolean", default: false },
    },
  });
  const report = await runBenchmarks(
    optionsSchema.parse({
      rows: values.rows,
      smallRows: values["small-rows"],
      skipWorkerd: values["skip-workerd"],
    }),
  );
  console.log(JSON.stringify(report, null, values.json ? undefined : 2));
  if (report.violations.length) process.exitCode = 1;
}

if (import.meta.main) {
  try {
    await main();
  } catch (error: unknown) {
    if (process.argv.includes("--json"))
      console.log(JSON.stringify({ violations: [String(error)] }));
    console.error(error);
    process.exitCode = 1;
  }
}
