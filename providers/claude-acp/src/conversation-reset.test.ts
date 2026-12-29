import assert from "node:assert/strict";
import { test } from "node:test";
import { forwardConversationResets } from "./conversation-reset.ts";

function queryOf(...messages: unknown[]): AsyncIterator<unknown> {
  return {
    async next(): Promise<IteratorResult<unknown>> {
      return messages.length === 0
        ? { done: true, value: undefined }
        : { done: false, value: messages.shift() };
    },
  };
}

function init(session_id: string): object {
  return { type: "system", subtype: "init", session_id };
}

function notification(newSessionId: string, trigger: string): object {
  return {
    sessionId: "outer",
    update: { sessionUpdate: "router_conversation_reset", newSessionId, trigger },
  };
}

test("only the init after clear identifies the transcript and its notification precedes delivery", async (): Promise<void> => {
  const events: unknown[] = [];
  const sent = Promise.withResolvers<void>();
  const release = Promise.withResolvers<void>();
  let publicationComplete = false;
  const agent = { ensureConsumer(_session: unknown, _sessionId: string): void {} };
  forwardConversationResets(agent, async (event: unknown): Promise<void> => {
    events.push(event);
    if (events.length === 1) {
      sent.resolve();
      await release.promise;
      publicationComplete = true;
    }
  });
  const reset = { type: "conversation_reset", new_conversation_id: "unused", trigger: "clear" };
  const query = queryOf(
    init("outer"),
    reset,
    { type: "system", subtype: "background_tasks_changed" },
    init("one"),
    init("one"),
    { ...reset, new_conversation_id: "unused-again" },
    init("two"),
    init("three"),
    { type: "conversation_reset" },
    init(""),
    init("four"),
  );
  const session = { query, claudeSessionId: "outer" };
  agent.ensureConsumer(session, "outer");
  agent.ensureConsumer(session, "outer");
  await query.next();
  const first = await Promise.race([query.next(), sent.promise]);
  assert.deepEqual(first, { done: false, value: reset });
  await query.next();
  assert.deepEqual(events, []);
  const delivery = query.next().then((chunk) => {
    assert.ok(publicationComplete, "init arrived before the reset notification settled");
    return chunk;
  });
  assert.equal(
    await Promise.race([sent.promise.then(() => "sent"), delivery.then(() => "early")]),
    "sent",
  );
  assert.deepEqual(events, [notification("one", "clear")]);
  release.resolve();
  assert.deepEqual(await delivery, { done: false, value: init("one") });
  while (!(await query.next()).done) {
    /* consume the remaining SDK messages */
  }
  assert.deepEqual(events, [
    notification("one", "clear"),
    notification("two", "clear"),
    notification("three", "session_init"),
    notification("four", "conversation_reset"),
  ]);
});

test("replacement queries follow a context restart and a respawn back to the outer session", async (): Promise<void> => {
  const events: unknown[] = [];
  const agent = { ensureConsumer(_session: unknown, _sessionId: string): void {} };
  forwardConversationResets(agent, async (event: unknown): Promise<void> => {
    events.push(event);
  });
  for (const claudeSessionId of ["original-inner", "replacement", undefined]) {
    const query = queryOf(init(claudeSessionId ?? "outer"));
    agent.ensureConsumer({ query, claudeSessionId }, "outer");
    await query.next();
  }
  assert.deepEqual(events, [
    notification("replacement", "session_restart"),
    notification("outer", "session_restart"),
  ]);
});
