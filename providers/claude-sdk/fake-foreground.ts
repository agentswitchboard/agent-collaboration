type Json = Record<string, unknown>;
// An interrupt must wake the reader even when the SDK is waiting for another input.
export class TurnInterrupt {
  private controller = new AbortController();

  readonly queued = new Map<string, string>();
  receipt(): object {
    const cancelled: string[] = [];
    for (const [id, text] of this.queued) {
      if (text === "already cancelled") {
        this.queued.delete(id);
        cancelled.push(id);
      }
    }
    this.interrupt();
    return { still_queued: [...this.queued.keys()], cancelled };
  }

  async cancelAsyncMessage(id: string): Promise<boolean> {
    const text = this.queued.get(id);
    if (text === "throws") throw Error("SDK cancellation failed");
    if (text === "too late") return false;
    return this.queued.delete(id);
  }

  async waitForInterrupt(): Promise<void> {
    if (!this.signal.aborted)
      await new Promise<void>((resolve) =>
        this.signal.addEventListener("abort", () => resolve(), { once: true }),
      );
  }

  get signal(): AbortSignal {
    return this.controller.signal;
  }

  interrupt(): void {
    this.controller.abort();
  }

  async *read(stream: AsyncIterable<unknown>): AsyncGenerator<unknown> {
    const inputs = stream[Symbol.asyncIterator]();
    let next = inputs.next();
    for (;;) {
      const interrupted = Promise.withResolvers<null>();
      const abort = (): void => interrupted.resolve(null);
      const signal = this.signal;
      signal.addEventListener("abort", abort, { once: true });
      const frame = signal.aborted ? null : await Promise.race([next, interrupted.promise]);
      signal.removeEventListener("abort", abort);
      if (frame === null) {
        this.controller = new AbortController();
        yield null;
      } else {
        if (frame.done) return;
        yield frame.value;
        next = inputs.next();
      }
    }
  }
}

export function* failedTurn(uuid: string, interrupted: boolean, tools = false): Generator<Json> {
  if (!interrupted)
    yield {
      type: "assistant",
      uuid,
      parent_tool_use_id: null,
      message: {
        id: uuid,
        model: "<synthetic>",
        content: [{ type: "text", text: "Sign in required" }],
      },
    };
  yield {
    type: "result",
    subtype: "error_during_execution",
    is_error: true,
    stop_reason: null,
    terminal_reason: interrupted ? (tools ? "aborted_tools" : "aborted_streaming") : "api_error",
    ...(interrupted ? {} : { api_error_status: 401, modelUsage: { "<synthetic>": {} } }),
    errors: [interrupted ? "Interrupted" : "Invalid API key"],
    user_message_uuid: uuid,
    user_message_uuids: [uuid],
  };
}
