// Part 0: publish the synthetic events through OpenCode's own bus + projector (in-memory SQLite) and record,
// after every event, (a) the event exactly as the bus hands it to subscribers (the server's /api/event frame is
// JSON.stringify of that payload: V/server/src/event-feed.ts:29) and (b) the page and inbox list the projector
// has at that point, encoded with the endpoint's own schema (V/protocol/src/groups/message.ts:54,106).
import { DateTime, Effect, Layer, Schema } from "effect";
import { TestClock, TestConsole } from "effect/testing";
import { Database } from "/Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages/core/src/database/database.ts";
import { LayerNode } from "/Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages/util/src/effect/layer-node.ts";
import { AppNodeBuilder } from "/Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages/core/src/effect/app-node-builder.ts";
import { Bus } from "/Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages/core/src/bus.ts";
import { Event } from "/Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages/schema/src/event.ts";
import { Project } from "/Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages/core/src/project.ts";
import { ProjectTable } from "/Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages/core/src/project/sql.ts";
import { AbsolutePath } from "/Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages/core/src/schema.ts";
import { SessionEvent } from "/Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages/core/src/session/event.ts";
import { SessionProjector } from "/Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages/core/src/session/projector.ts";
import { SessionInbox } from "/Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages/core/src/session/inbox.ts";
import { SessionStore } from "/Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages/core/src/session/store.ts";
import { SessionTable } from "/Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages/core/src/session/sql.ts";
import { SessionInbox as InboxSchema } from "/Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages/schema/src/session-inbox.ts";
import { PublicSessionMessage } from "/Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages/protocol/src/groups/message.ts";
import { eventID, eventTime, scenarios, sessionID, T0 } from "./scenario.ts";

const name = process.argv[2]!;
const out = process.argv[3];
const steps = scenarios[name];
if (!out || !steps) throw new Error("usage: bun projector-run.ts <base|rich> <fixture.json>");

const definitions = new Map<string, any>(SessionEvent.Definitions.map((definition: any) => [definition.type, definition]));
const encodePage = Schema.encodeSync(Schema.Array(PublicSessionMessage));
const encodeInbox = Schema.encodeSync(
  Schema.Array(Schema.Union([InboxSchema.User, InboxSchema.Synthetic, InboxSchema.Compaction])),
);

const layer = AppNodeBuilder.build(
  LayerNode.group([Database.node, Bus.node, SessionProjector.node, SessionInbox.node, SessionStore.node]),
  [Bus.node.replace(Bus.configured({ persist: true }))],
);

const program = Effect.gen(function* () {
  const db = (yield* Database.Service).db;
  const bus = yield* Bus.Service;
  const store = yield* SessionStore.Service;
  const inbox = yield* SessionInbox.Service;
  yield* db.insert(ProjectTable).values({ id: Project.ID.global, worktree: AbsolutePath.make("/synthetic"), sandboxes: [] }).run();
  yield* db
    .insert(SessionTable)
    .values({ id: sessionID as any, project_id: Project.ID.global, slug: "agree", directory: "/synthetic", title: "agreement", version: "test", agent: "fixture", model: { id: "fixture", providerID: "fixture" } } as any)
    .run();
  const wire: unknown[] = [];
  const unsubscribe = yield* bus.listen((event) => Effect.sync(() => void wire.push(JSON.parse(JSON.stringify(event)))));
  const snapshot = Effect.gen(function* () {
    const messages = yield* store.messages({ sessionID: sessionID as any, order: "asc" });
    const pending = yield* inbox.list(sessionID as any);
    const row = (yield* db.select().from(SessionTable).all()).find((item: any) => item.id === sessionID) as any;
    return {
      // The parts of the session record that session events change (V/core/src/session/projector.ts:73-84, 968-976).
      session: {
        agent: row.agent,
        model: row.model,
        cost: row.cost,
        tokens: { input: row.tokens_input, output: row.tokens_output, reasoning: row.tokens_reasoning, cache: { read: row.tokens_cache_read, write: row.tokens_cache_write } },
      },
      page: JSON.parse(JSON.stringify(encodePage(messages as any))),
      inbox: JSON.parse(JSON.stringify(encodeInbox(pending as any))),
    };
  });
  const cuts = [yield* snapshot];
  const eventsByCut: unknown[][] = [];
  for (const [index, [type, data, , metadata]] of steps.entries()) {
    yield* TestClock.setTime(eventTime(index));
    const before = wire.length;
    const definition = definitions.get(type);
    if (!definition) return yield* Effect.die(new Error("no definition for " + type));
    yield* bus.publish(definition, { sessionID, ...data } as any, { id: Event.ID.make(eventID(index)), ...(metadata ? { metadata } : {}) });
    yield* Effect.yieldNow;
    yield* Effect.yieldNow;
    eventsByCut.push(wire.slice(before));
    cuts.push(yield* snapshot);
  }
  yield* unsubscribe;
  return { sessionID, T0, steps: steps.map(([type, , label]) => ({ type, label })), eventsByCut, cuts };
});

const result = await Effect.runPromise(
  program.pipe(Effect.scoped, Effect.provide(Layer.provideMerge(layer, Layer.mergeAll(TestConsole.layer, TestClock.layer())))) as any,
);
await Bun.write(out, JSON.stringify(result, null, 1));
const r = result as any;
console.log("steps", r.steps.length, "cuts", r.cuts.length, "wire events per step", r.eventsByCut.map((e: unknown[]) => e.length).join(","));
