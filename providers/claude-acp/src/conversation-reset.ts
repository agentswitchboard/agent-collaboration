import * as z from "zod/mini";

const conversationChunk = z.object({
  done: z.literal(false),
  value: z.discriminatedUnion("type", [
    z.object({ type: z.literal("conversation_reset"), trigger: z.optional(z.unknown()) }),
    z.object({
      type: z.literal("system"),
      subtype: z.literal("init"),
      session_id: z.string().check(z.minLength(1)),
    }),
  ]),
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
  async function publish(sessionId: string, id: string, trigger: string): Promise<void> {
    if (ids.get(sessionId) === id) return;
    ids.set(sessionId, id);
    await send({
      sessionId,
      update: {
        sessionUpdate: "router_conversation_reset",
        newSessionId: id,
        trigger,
      },
    });
  }
  agent.ensureConsumer = function (
    session: unknown,
    sessionId: unknown,
    ...args: unknown[]
  ): unknown {
    if (object(session) && typeof sessionId === "string") {
      const query = session.query;
      const inner = session.claudeSessionId;
      const currentInner = typeof inner === "string" && inner.length > 0 ? inner : sessionId;
      if (!ids.has(sessionId)) ids.set(sessionId, currentInner);
      if (object(query) && !wrapped.has(query)) {
        const next = query.next;
        if (typeof next !== "function") throw new Error("Qualified Claude query lacks next");
        const restart =
          currentInner !== ids.get(sessionId)
            ? publish(sessionId, currentInner, "session_restart")
            : undefined;
        let pendingResetTrigger: string | undefined;
        query.next = async (...params: unknown[]): Promise<unknown> => {
          if (restart) await restart;
          const chunk: unknown = await Reflect.apply(next, query, params);
          const parsed = conversationChunk.safeParse(chunk);
          if (!parsed.success) return chunk;
          const message = parsed.data.value;
          // The reset announces a change. Only init names the transcript the CLI writes.
          if (message.type === "conversation_reset") {
            pendingResetTrigger =
              typeof message.trigger === "string" ? message.trigger : "conversation_reset";
          } else {
            const trigger = pendingResetTrigger ?? "session_init";
            pendingResetTrigger = undefined;
            await publish(sessionId, message.session_id, trigger);
          }
          return chunk;
        };
        wrapped.add(query);
      }
    }
    return Reflect.apply(ensure, agent, [session, sessionId, ...args]);
  };
}
