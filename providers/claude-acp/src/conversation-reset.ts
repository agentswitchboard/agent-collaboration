import * as z from "zod/mini";

const resetChunk = z.object({
  done: z.literal(false),
  value: z.object({
    type: z.literal("conversation_reset"),
    new_conversation_id: z.string().check(z.minLength(1)),
    trigger: z.optional(z.unknown()),
  }),
});
function object(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null;
}

export function forwardConversationResets(
  agent: Record<string, unknown>,
  send: (notification: unknown) => Promise<void>,
): void {
  const ensure = agent.ensureConsumer;
  if (typeof ensure !== "function") throw new Error("Qualified Claude agent lacks ensureConsumer");
  const ids = new Map<string, string>();
  const wrapped = new WeakSet<object>();
  async function publish(sessionId: string, id: string, trigger: unknown): Promise<void> {
    if (ids.get(sessionId) === id) return;
    ids.set(sessionId, id);
    await send({
      sessionId,
      update: {
        sessionUpdate: "router_conversation_reset",
        newSessionId: id,
        ...(typeof trigger === "string" ? { trigger } : {}),
      },
    });
  }
  agent.ensureConsumer = function (
    session: unknown,
    sessionId: unknown,
    ...args: unknown[]
  ): unknown {
    if (object(session) && typeof sessionId === "string") {
      if (!ids.has(sessionId)) ids.set(sessionId, sessionId);
      const query = session.query;
      const inner = session.claudeSessionId;
      if (object(query) && !wrapped.has(query)) {
        const next = query.next;
        if (typeof next !== "function") throw new Error("Qualified Claude query lacks next");
        const restart =
          typeof inner === "string" && inner.length > 0 && inner !== ids.get(sessionId)
            ? publish(sessionId, inner, "session_restart")
            : undefined;
        query.next = async (...params: unknown[]): Promise<unknown> => {
          if (restart) await restart;
          const chunk: unknown = await Reflect.apply(next, query, params);
          const reset = resetChunk.safeParse(chunk);
          if (reset.success)
            await publish(
              sessionId,
              reset.data.value.new_conversation_id,
              reset.data.value.trigger,
            );
          return chunk;
        };
        wrapped.add(query);
      }
    }
    return Reflect.apply(ensure, agent, [session, sessionId, ...args]);
  };
}
