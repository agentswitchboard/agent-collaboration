// Part 1: what our prototype's two hand-written forms emit for the same transcript.
// Event form: the real OpenCodeStream.publish, imported from the app (apps/agentswitchboard-tui/open-code-stream.ts:64-166).
//   Its frames are captured by adding a writer to the stream's own listener set, which is where send() fans out.
// Page form: SessionProjection is imported from the app; toOpenCodeMessage is NOT exported, so it is copied
//   verbatim below from apps/agentswitchboard-tui/open-code-shim.ts:266-284 (with the two constants it reads, :30-33).
//   transcriptPage (:243-264) is history().map(toOpenCodeMessage) plus paging; the client driver does the paging.
import { OpenCodeStream } from "/Users/shravansunder/code/projects/agentswitchboard-tui/apps/agentswitchboard-tui/open-code-stream.ts";
import { SessionProjection } from "/Users/shravansunder/code/projects/agentswitchboard-tui/apps/agentswitchboard-tui/session-projection.ts";

type TranscriptEntry = { readonly id: string; readonly kind: "user" | "notice" | "assistant"; readonly created: number; readonly text: string; readonly completed?: boolean };

// ---- verbatim copy: open-code-shim.ts:30-33 and :266-284 --------------------------------------
const fixtureModel = { id: "fixture", providerID: "fixture" };
const fixtureAgent = { id: "fixture" };
function toOpenCodeMessage(entry: TranscriptEntry): any {
  const message = { id: entry.id, time: { created: entry.created }, text: entry.text };
  switch (entry.kind) {
    case "user":
      return { ...message, type: "user" };
    case "notice":
      return { ...message, type: "synthetic", description: entry.text };
    case "assistant":
      return {
        id: entry.id,
        type: "assistant",
        time: { created: entry.created, ...(entry.completed ? { completed: entry.created } : {}) },
        agent: fixtureAgent.id,
        model: fixtureModel,
        content: [{ type: "text", text: entry.text }],
        ...(entry.completed ? { finish: "stop" } : {}),
      };
  }
}
// ---- end of verbatim copy ---------------------------------------------------------------------

const out = process.argv[2]!;
const sessionID = "ses_agree_0002";
const T0 = 1_800_000_100_000;
Date.now = () => T0 + 999; // publish() stamps turn events with Date.now(); fixed so two runs are identical
const entry = (id: string, kind: TranscriptEntry["kind"], second: number, text: string, completed?: boolean): TranscriptEntry => ({
  id,
  kind,
  created: T0 + second * 1000,
  text,
  ...(completed === undefined ? {} : { completed }),
});
const changes: { label: string; change: any }[] = [
  { label: "user entry", change: { kind: "entry", entry: entry("msg_p1_u1", "user", 1, "prompt p0000001z p0000002z") } },
  { label: "turn busy", change: { kind: "turn", status: "busy" } },
  { label: "assistant entry, first text", change: { kind: "entry", entry: entry("msg_p1_a1", "assistant", 2, "s0000001z") } },
  { label: "assistant entry, text grows", change: { kind: "entry", entry: entry("msg_p1_a1", "assistant", 2, "s0000001z s0000002z") } },
  { label: "progress", change: { kind: "progress" } },
  { label: "assistant entry, text grows again", change: { kind: "entry", entry: entry("msg_p1_a1", "assistant", 2, "s0000001z s0000002z s0000003z") } },
  { label: "assistant entry, completed", change: { kind: "entry", entry: entry("msg_p1_a1", "assistant", 2, "s0000001z s0000002z s0000003z s0000004z", true) } },
  { label: "notice entry", change: { kind: "entry", entry: entry("msg_p1_n1", "notice", 3, "notice n0000001z") } },
  { label: "turn idle", change: { kind: "turn", status: "idle" } },
  { label: "second user entry", change: { kind: "entry", entry: entry("msg_p1_u2", "user", 4, "prompt p0000003z") } },
  { label: "second assistant entry, first seen already completed", change: { kind: "entry", entry: entry("msg_p1_a2", "assistant", 5, "s0000005z s0000006z", true) } },
];

const projection = new SessionProjection({ cursor: { epoch: 1n, sequence: 0n }, entries: [] } as any);
const stream = new OpenCodeStream(() => {}, []);
const frames: string[] = [];
(stream as any).listeners.add((bytes: string) => frames.push(bytes));
const page = () => JSON.parse(JSON.stringify(projection.history().map(toOpenCodeMessage as any)));
const cuts = [{ page: page(), inbox: [] }];
const eventsByCut: unknown[][] = [];
changes.forEach(({ change }, index) => {
  const event = { ...change, cursor: { epoch: 1n, sequence: BigInt(index + 1) } };
  const applied = projection.apply(event);
  if (applied.kind !== "accepted") throw new Error("projection refused step " + index);
  const before = frames.length;
  stream.publish(sessionID, event);
  eventsByCut.push(frames.slice(before).map((frame) => JSON.parse(frame.replace(/^data: /, ""))));
  cuts.push({ page: page(), inbox: [] });
});
await Bun.write(out, JSON.stringify({ sessionID, steps: changes.map((c) => ({ type: c.change.kind, label: c.label })), eventsByCut, cuts }, null, 1));
console.log("steps", changes.length, "events per step", eventsByCut.map((e) => e.map((x: any) => x.type).join("+") || "(none)").join(" | "));
