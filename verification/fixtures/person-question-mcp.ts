/** Preview-only stdio server. A tool call stays open until the client answers its form. */
import { createInterface } from "node:readline";

const questionTool = {
  name: "ask_person_choice",
  description: "Ask a person to pick a verification choice and return the answer.",
  annotations: { readOnlyHint: true, destructiveHint: false, openWorldHint: false },
  inputSchema: {
    type: "object",
    properties: {
      mark: {
        type: "string",
        description: "Unique verification mark echoed into the question prompt",
      },
    },
    required: ["mark"],
    additionalProperties: false,
  },
};

type RequestId = number | string;
const pendingCalls = new Map<number, RequestId>();
let nextQuestionId = 1000;

function send(message: Record<string, unknown>): void {
  process.stdout.write(`${JSON.stringify({ jsonrpc: "2.0", ...message })}\n`);
}

function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function askPerson(callId: RequestId, args: unknown): void {
  const mark = isObject(args) && typeof args.mark === "string" ? args.mark.trim() : "";
  const id = nextQuestionId++;
  pendingCalls.set(id, callId);
  send({
    id,
    method: "elicitation/create",
    params: {
      mode: "form",
      message: `Pick a verification choice for ${mark || "check"}.`,
      requestedSchema: {
        type: "object",
        properties: {
          choice: {
            type: "string",
            title: "Choice",
            description: "Choose amber or cobalt",
            enum: ["amber", "cobalt"],
          },
        },
        required: ["choice"],
      },
    },
  });
}

function finishCall(questionId: number, result: unknown): void {
  const id = pendingCalls.get(questionId);
  if (id === undefined) return;
  pendingCalls.delete(questionId);
  if (!isObject(result) || typeof result.action !== "string") {
    send({ id, error: { code: -32603, message: "No elicitation result" } });
    return;
  }
  const text = JSON.stringify({ action: result.action, content: result.content ?? {} });
  send({ id, result: { content: [{ type: "text", text }] } });
}

function handleLine(line: string): void {
  let message: unknown;
  try {
    message = JSON.parse(line);
  } catch {
    return;
  }
  if (!isObject(message)) return;
  const { id, method, params } = message;
  if (typeof id !== "string" && typeof id !== "number") return;
  if (method === undefined) {
    if (typeof id === "number") finishCall(id, message.result);
    return;
  }
  if (method === "initialize") {
    const protocolVersion =
      isObject(params) && typeof params.protocolVersion === "string"
        ? params.protocolVersion
        : "2025-06-18";
    send({
      id,
      result: {
        protocolVersion,
        capabilities: { tools: {} },
        serverInfo: { name: "preview-person-question", version: "0.1.0" },
      },
    });
  } else if (method === "tools/list") {
    send({ id, result: { tools: [questionTool] } });
  } else if (method === "tools/call" && isObject(params) && params.name === questionTool.name) {
    askPerson(id, params.arguments);
  } else {
    send({ id, error: { code: -32601, message: "Unknown method or tool" } });
  }
}

createInterface({ input: process.stdin, crlfDelay: Infinity }).on("line", handleLine);
