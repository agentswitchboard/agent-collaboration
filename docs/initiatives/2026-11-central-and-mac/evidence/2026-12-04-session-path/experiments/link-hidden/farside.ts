// The "far side" for the link-hidden experiment: what the session machine produces over time, and a
// small projector that turns those events into the stored messages and inbox a page read returns.
// Shared by the drawn run (experiment.ts) and the headless state comparison (headless.ts).
// All content is synthetic: numbered tokens (`s0000001z` reply 1, `t0000001z` reply 2, `p…` prompts).
type Json = null | boolean | number | string | Json[] | { [key: string]: Json };
export type JsonObject = { [key: string]: Json };

export const SESSION = "ses_exp0001";
export const A1 = "msg_live_asst_01";
export const A2 = "msg_live_asst_02";
export const TOOL = "call_live_0001";
export const MODEL = { id: "fixture", providerID: "fixture" };
const TOKENS = { input: 2500, output: 500, reasoning: 100, cache: { read: 1000, write: 0 } };
export const TOKEN_INTERVAL_MS = 20; // 50 tokens a second

export interface FarEvent {
  /** Far-side time, ms after the turn started. */
  readonly at: number;
  /** Event id, assigned by the far side when it produces the event. */
  readonly id?: string;
  readonly type: string;
  readonly data: JsonObject;
}

export const tokenOf = (letter: string, n: number): string => `${letter}${String(n).padStart(7, "0")}z`;
/** One delta per token; the separator rides on the token so the whole text is the deltas joined. */
export const deltaOf = (letter: string, n: number): string => tokenOf(letter, n) + (n % 48 === 0 ? "\n\n" : " ");
export const textOf = (letter: string, count: number): string => {
  let text = "";
  for (let n = 1; n <= count; n++) text += deltaOf(letter, n);
  return text;
};

export interface TimelineSpec {
  readonly preDropMs: number; // reply 1 streams this long before the link drops
  readonly outageMs: number; // 0 for the control: same far-side timeline, link never drops
  readonly realOutageMs: number; // the outage length the far-side timeline is shaped for
  readonly tailMs: number; // reply 2 ends this long after the return
}
export interface Timeline {
  readonly events: FarEvent[];
  readonly dropAt: number;
  readonly returnAt: number;
  readonly reply1Tokens: number;
  readonly reply2Tokens: number;
  readonly endAt: number;
}

/**
 * Far side, relative to the drop D and return R:
 *   0: execution started, step A1, text block, reply 1 tokens at 50/s
 *   D+1000: reply 1 finishes (text.ended whole text)
 *   D+1200: tool input started + called; D+1800: tool success
 *   D+2000: step A1 ended; step A2 started; reply 2 tokens at 50/s
 *   R+tail: reply 2 finishes; step A2 ended; execution succeeded
 */
export function buildTimeline(spec: TimelineSpec): Timeline {
  const D = spec.preDropMs;
  const R = D + spec.realOutageMs;
  const events: FarEvent[] = [];
  const push = (at: number, type: string, data: JsonObject) => events.push({ at, type, data });
  push(0, "session.execution.started", {});
  push(0, "session.step.started", { assistantMessageID: A1, agent: "fixture", model: MODEL, started: 0 });
  push(0, "session.text.started", { assistantMessageID: A1, ordinal: 0 });
  const reply1End = D + 1000;
  const reply1Tokens = Math.floor(reply1End / TOKEN_INTERVAL_MS);
  for (let n = 1; n <= reply1Tokens; n++)
    push(n * TOKEN_INTERVAL_MS, "session.text.delta", { assistantMessageID: A1, ordinal: 0, delta: deltaOf("s", n) });
  push(reply1End, "session.text.ended", { assistantMessageID: A1, ordinal: 0, text: textOf("s", reply1Tokens) });
  push(D + 1200, "session.tool.input.started", { assistantMessageID: A1, id: TOOL, name: "shell" });
  push(D + 1200, "session.tool.called", {
    assistantMessageID: A1,
    id: TOOL,
    input: { command: "echo LIVETOOL x0000001z", description: "Synthetic live tool" },
    executed: false,
  });
  push(D + 1800, "session.tool.success", {
    assistantMessageID: A1,
    id: TOOL,
    content: [{ type: "text", text: "LIVETOOLOUTPUT x0000002z" }],
    metadata: { status: "exited", truncated: false, exit: 0 },
    executed: false,
  });
  push(D + 2000, "session.step.ended", { assistantMessageID: A1, finish: "tool-calls", cost: 0.01, tokens: TOKENS });
  push(D + 2000, "session.step.started", { assistantMessageID: A2, agent: "fixture", model: MODEL, started: D + 2000 });
  push(D + 2000, "session.text.started", { assistantMessageID: A2, ordinal: 0 });
  const reply2End = R + spec.tailMs;
  const reply2Tokens = Math.floor((reply2End - (D + 2000)) / TOKEN_INTERVAL_MS);
  for (let n = 1; n <= reply2Tokens; n++)
    push(D + 2000 + n * TOKEN_INTERVAL_MS, "session.text.delta", { assistantMessageID: A2, ordinal: 0, delta: deltaOf("t", n) });
  push(reply2End, "session.text.ended", { assistantMessageID: A2, ordinal: 0, text: textOf("t", reply2Tokens) });
  push(reply2End, "session.step.ended", { assistantMessageID: A2, finish: "stop", cost: 0.01, tokens: TOKENS });
  push(reply2End, "session.execution.succeeded", {});
  // `started` is far-side time; the caller converts it to epoch when it stamps events.
  return { events, dropAt: D, returnAt: R, reply1Tokens, reply2Tokens, endAt: reply2End };
}

// ---- Projector: events -> stored messages and inbox (what a page read and an inbox read return) ----
type Msg = { [key: string]: any };
export class Projector {
  readonly live: Msg[] = [];
  inbox: Msg[] = [];
  running = false;
  apply(type: string, data: JsonObject, created: number): void {
    const assistant = (id: unknown) => this.live.find((m) => m.id === id && m.type === "assistant");
    switch (type) {
      case "session.execution.started":
        this.running = true;
        return;
      case "session.execution.succeeded":
        this.running = false;
        return;
      case "session.step.started":
        this.live.push({ id: data.assistantMessageID, type: "assistant", agent: data.agent, model: data.model, content: [], time: { created: data.started } });
        return;
      case "session.text.started":
        assistant(data.assistantMessageID)?.content.push({ type: "text", text: "" });
        return;
      case "session.text.delta": {
        const part = assistant(data.assistantMessageID)?.content.findLast((p: Msg) => p.type === "text");
        if (part) part.text += data.delta;
        return;
      }
      case "session.text.ended": {
        const part = assistant(data.assistantMessageID)?.content.findLast((p: Msg) => p.type === "text");
        if (part) part.text = data.text;
        return;
      }
      case "session.tool.input.started":
        assistant(data.assistantMessageID)?.content.push({ type: "tool", id: data.id, name: data.name, state: { status: "streaming", input: "" }, time: { created } });
        return;
      case "session.tool.called": {
        const tool = assistant(data.assistantMessageID)?.content.find((p: Msg) => p.type === "tool" && p.id === data.id);
        if (tool) {
          tool.executed = data.executed;
          tool.state = { status: "running", input: data.input, metadata: {} };
          tool.time.ran = created;
        }
        return;
      }
      case "session.tool.success": {
        const tool = assistant(data.assistantMessageID)?.content.find((p: Msg) => p.type === "tool" && p.id === data.id);
        if (tool) {
          tool.state = { status: "completed", input: tool.state.input, content: data.content, metadata: data.metadata };
          tool.time.completed = created;
        }
        return;
      }
      case "session.step.ended": {
        const m = assistant(data.assistantMessageID);
        if (m) Object.assign(m, { finish: data.finish, cost: data.cost, tokens: data.tokens, time: { ...m.time, completed: created } });
        return;
      }
      case "session.inbox.enqueued":
        this.inbox.push({ id: data.inboxID, sessionID: SESSION, time: { created }, ...(data.item as JsonObject) });
        return;
      case "session.inbox.delivered": {
        const item = this.inbox.find((i) => i.id === data.inboxID);
        this.inbox = this.inbox.filter((i) => i.id !== data.inboxID);
        if (item) this.live.push({ id: item.id, type: "user", ...item.payload, time: { created } });
        return;
      }
    }
  }
}

/** A sorted queue of far-side events with a projector; prompts can be added while it runs. */
export class FarSide {
  private queue: FarEvent[];
  private produced = 0;
  readonly projector = new Projector();
  constructor(timeline: Timeline, private readonly epochAtStart: number) {
    this.queue = [...timeline.events];
  }
  epochOf(at: number): number {
    return this.epochAtStart + at;
  }
  /** Produces every event due by far-side time `now`, in order, applying each to the projector. */
  due(now: number): Array<FarEvent & { id: string; created: number; data: JsonObject }> {
    const out: Array<FarEvent & { id: string; created: number; data: JsonObject }> = [];
    while (this.queue.length > 0 && this.queue[0]!.at <= now) {
      const event = this.queue.shift()!;
      const created = this.epochOf(event.at);
      const data =
        event.type === "session.step.started" ? { ...event.data, started: this.epochOf(event.data.started as number) } : event.data;
      this.projector.apply(event.type, data, created);
      out.push({ ...event, id: `evt_far_${String(++this.produced).padStart(6, "0")}`, data, created });
    }
    return out;
  }
  remaining(): number {
    return this.queue.length;
  }
  /** The far side admits a prompt at far-side time `at`: echo 100 ms later, delivered (steer) 1 s later. */
  acceptPrompt(at: number, id: string, text: string): void {
    this.insert({ at: at + 100, type: "session.inbox.enqueued", data: { inboxID: id, item: { type: "user", payload: { text }, delivery: "steer" } } });
    this.insert({ at: at + 1100, type: "session.inbox.delivered", data: { inboxID: id } });
  }
  private insert(event: FarEvent): void {
    let i = this.queue.findIndex((e) => e.at > event.at);
    if (i < 0) i = this.queue.length;
    this.queue.splice(i, 0, event);
  }
}

/**
 * HIDDEN variant (ii): replace the buffered deltas of each text block with one whole text.
 * A block that ended inside the buffer keeps only its text.ended. A block still open at the end of the
 * buffer gets a synthetic text.ended carrying the text so far, placed where its last delta was.
 */
export function compressBuffered<E extends { type: string; id: string; data: JsonObject }>(buffered: E[], wholeSoFar: (assistantID: string) => string): E[] {
  const key = (e: E) => `${e.data.assistantMessageID}/${e.data.ordinal}`;
  const ended = new Set(buffered.filter((e) => e.type === "session.text.ended").map(key));
  const lastDelta = new Map<string, number>();
  buffered.forEach((e, i) => e.type === "session.text.delta" && lastDelta.set(key(e), i));
  const out: E[] = [];
  buffered.forEach((e, i) => {
    if (e.type !== "session.text.delta") return out.push(e);
    if (ended.has(key(e))) return; // the block's text.ended in the buffer carries the whole text
    if (lastDelta.get(key(e)) !== i) return;
    out.push({ ...e, id: `${e.id}_whole`, type: "session.text.ended", data: { assistantMessageID: e.data.assistantMessageID, ordinal: e.data.ordinal, text: wholeSoFar(e.data.assistantMessageID as string) } });
  });
  return out;
}
