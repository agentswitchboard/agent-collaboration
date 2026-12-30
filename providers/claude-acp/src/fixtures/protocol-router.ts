import assert from "node:assert/strict";

export function ndJsonStream(output: WritableStream, input: ReadableStream): object {
  assert.ok(output instanceof WritableStream);
  assert.ok(input instanceof ReadableStream);
  return { output, input };
}

interface FixtureRouter {
  connect(stream: object): { closed: Promise<void> };
}

export function fixtureProtocolRouter(
  createAgent: () => object,
): (logger: unknown, onAgent: (agent: object) => void, protocols: string) => FixtureRouter {
  return function acpProtocolRouter(
    _logger: unknown,
    onAgent: (agent: object) => void,
    protocols: string,
  ): FixtureRouter {
    assert.equal(protocols, "v1");
    return {
      connect(stream: object): { closed: Promise<void> } {
        assert.ok(stream);
        const closed = new Promise<void>((resolve): void => {
          process.stdin.once("end", resolve);
        });
        const agent = Object.assign(createAgent(), { ensureConsumer(): void {} });
        const hook = process.env.ROUTER_TEST_AUTH_HOOK;
        if (hook !== "missing") {
          const authStatus = hook === "invalid" ? {} : { useSettings(): void {} };
          Object.assign(agent, { authStatus });
        }
        onAgent(agent);
        return { closed };
      },
    };
  };
}
