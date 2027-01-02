// Exercises Central's keep-warm overrides (wakes/DEL-02, initiative/D99) in a
// SQLite Durable Object, reopening the object after every applying request:
// compiled defaults, narrowest-scope precedence, kept override ids, paging,
// keyed resolution among many rows, and refusal of corrupt or foreign input.
import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { z } from "zod";
import { WorkerdStorage, centralTestBundle } from "./workerd-storage.ts";

const fixtureTime = Date.parse("2026-11-22T10:00:00.000Z");
const id = (number: number): string =>
  `019ac1c0-0000-7000-8000-${number.toString(16).padStart(12, "0")}`;
const organization = id(700);
const subject = {
  organization,
  workspace: id(2),
  machine: id(3),
  session: id(4),
};
const scope = {
  org: { kind: "org", id: organization },
  workspace: { kind: "workspace", id: subject.workspace },
  machine: { kind: "machine", id: subject.machine },
  session: { kind: "session", id: subject.session },
} as const;
const disabled = { kind: "disabled" } as const;
const enabled = (everyMinutes: number, maxPings: number) =>
  ({ kind: "enabled", everyMinutes, maxPings }) as const;
const claudeDefault = enabled(55, 3);

const jsonSchema = z.json();
type JsonValue = z.infer<typeof jsonSchema>;
const responseSchema = z.strictObject({ reply: jsonSchema, rowsRead: z.int().nonnegative() });
type CaseResponse = z.infer<typeof responseSchema>;

let central: WorkerdStorage;

before(async () => {
  central = await WorkerdStorage.start(centralTestBundle());
});

after(async () => {
  await central?.close();
});

async function fetchCase(
  object: string,
  operation: "keep-warm" | "crash",
  body: JsonValue,
  migrator = "sessions",
): Promise<Response> {
  return fetch(`${central.origin}/test-support/storage/${organization}.${object}/${operation}`, {
    method: "POST",
    headers: { "x-case-migrator": JSON.stringify(migrator) },
    body: JSON.stringify(body),
  });
}

/** One keep-warm call in its own transaction, then a reopened object. */
async function call(object: string, command: JsonValue, now = fixtureTime): Promise<CaseResponse> {
  const response = await fetchCase(object, "keep-warm", { nowMs: now, command });
  assert.equal(response.status, 200, await response.clone().text());
  const crash = await fetchCase(object, "crash", null);
  assert.equal(crash.ok, false);
  await crash.text();
  return responseSchema.parse(await response.json());
}

async function reply(object: string, command: JsonValue, now = fixtureTime): Promise<JsonValue> {
  return (await call(object, command, now)).reply;
}

const set = (
  scopeInput: JsonValue,
  harness: string,
  policy: JsonValue,
  overrideId: number,
): JsonValue => ({ kind: "set", scope: scopeInput, harness, policy, overrideId: id(overrideId) });
const resolve = (harness: string): JsonValue => ({
  kind: "resolve",
  subject: { ...subject, harness },
});
const override = (scopeInput: JsonValue, overrideId: number): JsonValue => ({
  kind: "override",
  scope: scopeInput,
  overrideId: id(overrideId),
});
const compiled = { kind: "compiledDefault" };

test("Workerd resolves the narrowest override, keeps its id when set again, and falls back when cleared", async () => {
  const object = "keep-warm-precedence";
  await reply(object, { kind: "seed" });
  for (const [harness, policy] of [
    ["claude", claudeDefault],
    ["antigravity", enabled(23, 2)],
    ["codex", disabled],
    ["cursor", disabled],
  ] as const) {
    assert.deepEqual(await reply(object, resolve(harness)), {
      policy,
      source: compiled,
    });
  }

  await reply(object, set(scope.org, "claude", enabled(20, 1), 0x101));
  await reply(object, set(scope.workspace, "claude", enabled(25, 2), 0x102));
  const first = await reply(object, set(scope.session, "claude", disabled, 0x103));
  await reply(object, set(scope.session, "codex", enabled(10, 1), 0x104));
  assert.deepEqual(await reply(object, resolve("claude")), {
    policy: disabled,
    source: override(scope.session, 0x103),
  });
  assert.deepEqual(await reply(object, resolve("codex")), {
    policy: enabled(10, 1),
    source: override(scope.session, 0x104),
  });

  const later = fixtureTime + 60_000;
  const again = await reply(object, set(scope.session, "claude", enabled(30, 3), 0x105), later);
  assert.deepEqual(again, {
    ...z.record(z.string(), jsonSchema).parse(first),
    policy: enabled(30, 3),
    updatedAt: new Date(later).toISOString(),
  });
  assert.deepEqual(await reply(object, resolve("claude")), {
    policy: enabled(30, 3),
    source: override(scope.session, 0x103),
  });

  const clear = { kind: "clear", scope: scope.session, harness: "claude" };
  assert.deepEqual(await reply(object, clear), { result: "cleared" });
  assert.deepEqual(await reply(object, clear), { result: "notFound" });
  assert.deepEqual(await reply(object, resolve("claude")), {
    policy: enabled(25, 2),
    source: override(scope.workspace, 0x102),
  });
  assert.deepEqual(await reply(object, resolve("cursor")), { policy: disabled, source: compiled });
});

test("Workerd resolves from the subject's keyed rows only, among 10,000 unrelated overrides", async () => {
  const object = "keep-warm-budget";
  await reply(object, { kind: "seed" });
  await reply(object, { kind: "seedUnrelated", count: 10_000 });
  const none = await call(object, resolve("claude"));
  assert.deepEqual(none.reply, { policy: claudeDefault, source: compiled });
  assert.equal(none.rowsRead, 0);

  for (const [index, scopeInput] of Object.values(scope).entries()) {
    await reply(object, set(scopeInput, "claude", disabled, 0x201 + index));
  }
  const all = await call(object, resolve("claude"));
  assert.deepEqual(all.reply, { policy: disabled, source: override(scope.session, 0x204) });
  assert.ok(all.rowsRead <= 4, `resolution read ${all.rowsRead} rows`);
});

test("Workerd pages every override once in key order", async () => {
  const object = "keep-warm-pages";
  await reply(object, { kind: "seed" });
  let next = 0x301;
  for (const scopeInput of Object.values(scope)) {
    for (const harness of ["codex", "claude"]) {
      await reply(object, set(scopeInput, harness, disabled, next));
      next += 1;
    }
  }
  const pageSchema = z.strictObject({
    overrides: z.array(
      z.looseObject({ scope: z.looseObject({ kind: z.string() }), harness: z.string() }),
    ),
    next: jsonSchema,
  });
  const seen: string[] = [];
  let cursor: JsonValue = null;
  do {
    const page = pageSchema.parse(await reply(object, { kind: "list", after: cursor, size: 3 }));
    assert.ok(page.overrides.length <= 3);
    seen.push(...page.overrides.map((row) => `${row.scope.kind}/${row.harness}`));
    cursor = page.next;
  } while (cursor !== null);
  assert.deepEqual(seen, [...seen].sort());
  assert.equal(new Set(seen).size, 8);
  assert.equal(seen.length, 8);
  assert.deepEqual(await reply(object, { kind: "list", after: null, size: 0 }), {
    result: "invalidPageSize",
  });
});

test("Workerd refuses a corrupt row, another organization, a non-v7 id and an out-of-range cadence", async () => {
  const object = "keep-warm-refusals";
  await reply(object, { kind: "seed" });
  const foreign = { kind: "org", id: id(701) };
  assert.deepEqual(await reply(object, set(foreign, "claude", disabled, 0x401)), {
    result: "wrongOrganization",
  });
  assert.deepEqual(
    await reply(object, {
      kind: "set",
      scope: scope.machine,
      harness: "claude",
      policy: disabled,
      overrideId: "019ac1c0-0000-4000-8000-000000000402",
    }),
    { result: "invalidIdentifier" },
  );
  assert.deepEqual(await reply(object, set(scope.machine, "claude", enabled(0, 8), 0x403)), {
    result: "EveryMinutesOutOfRange",
  });
  assert.deepEqual(await reply(object, set(scope.machine, "claude", enabled(55, 1001), 0x404)), {
    result: "MaxPingsOutOfRange",
  });

  await reply(object, {
    kind: "storeEnabledWithoutCadence",
    scope: scope.machine,
    harness: "claude",
    overrideId: id(0x405),
  });
  const response = await fetchCase(object, "keep-warm", {
    nowMs: fixtureTime,
    command: resolve("claude"),
  });
  assert.equal(response.status, 409, await response.clone().text());
  const { failure } = z.strictObject({ failure: z.string() }).parse(await response.json());
  assert.match(failure, /keep_warm_overrides\.every_minutes/);
});

test("Workerd upgrades a filled 0044 store and updates the migrated row", async () => {
  const object = "keep-warm-upgrade";
  const seeded = await fetchCase(
    object,
    "keep-warm",
    { nowMs: fixtureTime, command: { kind: "seedLegacy" } },
    "beforeWarmPings",
  );
  assert.equal(seeded.status, 200, await seeded.clone().text());
  assert.deepEqual(responseSchema.parse(await seeded.json()).reply, { seeded: true });
  const crash = await fetchCase(object, "crash", null, "beforeWarmPings");
  assert.equal(crash.ok, false);
  await crash.text();
  const page = z
    .object({ overrides: z.array(z.object({ overrideId: z.string(), policy: jsonSchema })) })
    .parse(await reply(object, { kind: "list", after: null, size: 10 }));
  assert.deepEqual(Object.fromEntries(page.overrides.map((row) => [row.overrideId, row.policy])), {
    [id(51)]: enabled(23, 2),
    [id(52)]: enabled(55, 3),
    [id(53)]: enabled(20, 2),
    [id(54)]: enabled(120, 1),
    [id(55)]: disabled,
    [id(56)]: disabled,
    [id(57)]: enabled(25, 7),
  });
  assert.deepEqual(await reply(object, resolve("claude")), {
    policy: disabled,
    source: { kind: "sessionToggleOff", inheritedEveryMinutes: 55, inheritedMaxPings: 3 },
  });
  const updated = await reply(
    object,
    set(scope.workspace, "antigravity", enabled(60, 2), 80),
    fixtureTime + 1000,
  );
  assert.deepEqual(z.object({ overrideId: z.string(), policy: jsonSchema }).parse(updated), {
    overrideId: id(54),
    policy: enabled(60, 2),
  });
});
