import assert from "node:assert/strict";
import { test } from "node:test";
import { forwardConversationResets } from "./conversation-reset.ts";
class Query {
  private readonly ids: string[];
  constructor(ids: string[]) {
    this.ids = ids;
  }
  async next(): Promise<unknown> {
    return {
      done: false,
      value: {
        type: "conversation_reset",
        new_conversation_id: this.ids.shift(),
        trigger: "clear",
      },
    };
  }
}
test("resets arrive once in order before the SDK consumer sees them", async (): Promise<void> => {
  const events: unknown[] = [];
  const sent = Promise.withResolvers<void>();
  const release = Promise.withResolvers<void>();
  const agent = { ensureConsumer(_session: unknown, _sessionId: string): void {} };
  forwardConversationResets(agent, async (event: unknown): Promise<void> => {
    events.push(event);
    sent.resolve();
    await release.promise;
  });
  const session = { query: new Query(["one", "one", "two", ""]), claudeSessionId: "outer" };
  agent.ensureConsumer(session, "outer");
  agent.ensureConsumer(session, "outer");
  let delivered = false;
  const first = session.query.next().then((): void => {
    delivered = true;
  });
  await sent.promise;
  assert.equal(delivered, false);
  release.resolve();
  await first;
  await session.query.next();
  await session.query.next();
  await session.query.next();
  const fresh = { query: new Query(["three"]), claudeSessionId: "three" };
  agent.ensureConsumer(fresh, "outer");
  await fresh.query.next();
  assert.deepEqual(
    events,
    ["one", "two", "three"].map((id: string) => ({
      sessionId: "outer",
      update: {
        sessionUpdate: "router_conversation_reset",
        newSessionId: id,
        trigger: id === "three" ? "session_restart" : "clear",
      },
    })),
  );
});
