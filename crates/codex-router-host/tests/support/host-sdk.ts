// The test package re-exports the same SDK stand-in as the Rust bridge tests.
// Each Host selects the observation it needs in its private package.
import { appendFileSync } from "node:fs";
import * as sdk from "../../../../providers/claude-sdk/fake-sdk.ts";
import { arrayField, field, textField, objectSchema } from "../../../../verification/exact-json.ts";
import {
  startReleaseBarrier,
  fileAppears,
} from "../../../../verification/fixtures/release-barrier.ts";
export * from "../../../../providers/claude-sdk/fake-sdk.ts";

type Scenario = "notices" | "warm" | "daily" | "offers" | "routing" | "known";
let receipt: string;
let scenario: Scenario;

export function configure(path: string, test: Scenario): void {
  receipt = path;
  scenario = test;
  if (test === "notices" || test === "warm") startReleaseBarrier(receipt);
}

function record(observation: object): void {
  appendFileSync(receipt, JSON.stringify(observation) + "\n", { mode: 0o600 });
}

export function forkSession(sessionId: string): object {
  record({ method: "forkSession", sessionId });
  return sdk.forkSession();
}
export function deleteSession(sessionId: string): void {
  record({ method: "deleteSession", sessionId });
}
export function getSessionMessages(): object[] {
  if (scenario === "routing") appendFileSync(receipt, "load\n");
  return [];
}

function observedContent(content: unknown[]): unknown[] {
  return content.map((block) => {
    if (field(block, "type") !== "image") return block;
    const image = textField(block, "source", "data");
    if (image.length <= 1024) return block;
    const bytes = Buffer.from(image, "base64");
    const expected = Buffer.alloc(10 * 1024 * 1024);
    expected.set([137, 80, 78, 71, 13, 10, 26, 10]);
    if (!bytes.equals(expected)) throw Error("unexpected image bytes");
    return { type: "image", verifiedBytes: bytes.length };
  });
}

async function* observe(
  prompt: AsyncIterable<unknown>,
  sessionId: string,
): AsyncGenerator<unknown> {
  for await (const input of prompt) {
    const content = field(input, "message", "content");
    const blocks =
      typeof content === "string"
        ? [{ type: "text", text: content }]
        : arrayField(input, "message", "content");
    if (scenario === "daily") {
      record({ method: "prompt", sessionId, prompt: observedContent(blocks) });
    } else if (scenario === "notices" || scenario === "warm") {
      record({ method: "prompt", sessionId, prompt: blocks });
    }
    yield input;
  }
}

function state(state: string): object {
  return { type: "system", subtype: "session_state_changed", state };
}

function backgroundAnswer(text: string): object {
  return {
    type: "assistant",
    uuid: "01900000-0000-7000-8000-000000000077",
    parent_tool_use_id: null,
    message: { id: "background-answer", model: "haiku", content: [{ type: "text", text }] },
  };
}
function backgroundResult(): object {
  return {
    type: "result",
    subtype: "success",
    is_error: false,
    stop_reason: "end_turn",
    origin: { kind: "task-notification" },
    uuid: "01900000-0000-7000-8000-000000000078",
  };
}

async function* replies(events: AsyncIterable<unknown>): AsyncGenerator<unknown> {
  let first = true;
  for await (const event of events) {
    if (scenario === "notices" && field(event, "type") === "assistant") {
      yield {
        ...objectSchema.parse(event),
        message: {
          ...objectSchema.parse(field(event, "message")),
          content: [{ type: "text", text: "beforeafter" }],
        },
      };
    } else yield event;
    if (
      !first ||
      field(event, "type") !== "system" ||
      field(event, "subtype") !== "session_state_changed" ||
      field(event, "state") !== "idle"
    )
      continue;
    first = false;
    if (scenario === "warm") {
      await fileAppears(receipt + ".own-turn-1");
      yield state("running");
      yield backgroundAnswer("own answer 1");
      await fileAppears(receipt + ".own-turn-end-1");
      yield backgroundResult();
      yield state("idle");
    }
  }
}

type Input = Parameters<typeof sdk.query>[0] & { options: { sessionId?: string; resume?: string } };

export function query(input: Input): object {
  const { sessionId, resume, mcpServers } = input.options;
  const id = sessionId ?? resume;
  if (typeof input.prompt === "string" || !id) throw Error("missing Host session");
  if (scenario === "known" || scenario === "notices") {
    const server = mcpServers?.["router-session"];
    if (!server || !("headers" in server) || !server.headers?.Authorization)
      throw Error("missing session authorization");
    record({ method: "query", sessionId: id, authorization: server.headers.Authorization });
  }
  const cancelled = Promise.withResolvers<void>();
  let held: string | undefined;
  let background = false;
  const stream = observe(input.prompt, id);
  async function* messages(): AsyncGenerator<unknown> {
    for await (const message of stream) {
      if (scenario === "notices" || scenario === "daily") {
        const content = field(message, "message", "content");
        if (Array.isArray(content) && field(content[0], "text") === "hold")
          held = textField(message, "uuid");
      }
      background =
        scenario === "notices" &&
        arrayField(message, "message", "content").some(
          (part) => field(part, "text") === "leave a command in the background",
        );
      yield message;
    }
  }
  const session = sdk.query({ prompt: messages(), options: input.options });
  if (scenario === "offers") {
    if (!("setPermissionMode" in session) || typeof session.setPermissionMode !== "function")
      throw Error("missing mode setter");
    const apply = session.setPermissionMode;
    session.setPermissionMode = (mode: string) => apply(mode === "auto" ? "acceptEdits" : mode);
  }
  if (scenario === "daily" || scenario === "warm" || scenario === "notices") {
    if (!("interrupt" in session) || typeof session.interrupt !== "function")
      throw Error("missing interrupt");
    const interrupt = session.interrupt;
    session.interrupt = () => {
      record({ method: "interrupt", sessionId: id });
      cancelled.resolve();
      return interrupt();
    };
  }
  if (!isIterable(session)) throw Error("missing SDK stream");
  const events = session[Symbol.asyncIterator]();
  session[Symbol.asyncIterator] = async function* (): AsyncGenerator<unknown> {
    for await (const event of replies({ [Symbol.asyncIterator]: () => events })) {
      yield event;
      if (held && field(event, "type") === "stream_event") {
        // A held SDK query answers a real interruption with the interrupted input ID.
        await cancelled.promise;
        yield {
          type: "result",
          subtype: "success",
          result: "",
          is_error: false,
          stop_reason: "cancelled",
          user_message_uuids: [held],
        };
        held = undefined;
        yield state("idle");
      }
      if (background && field(event, "type") === "system" && field(event, "state") === "idle") {
        await fileAppears(receipt + ".command-ends");
        yield state("running");
        yield backgroundAnswer("FERTIG");
        yield backgroundResult();
        yield state("idle");
      }
    }
  };
  return session;
}

function isIterable(value: object): value is AsyncIterable<unknown> {
  return Symbol.asyncIterator in value && typeof value[Symbol.asyncIterator] === "function";
}
