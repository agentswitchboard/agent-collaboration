// Synthetic session history for the client-load experiment. Lorem filler, counters and markers only.
// A message's content depends on its distance from the newest message (and the seed), not on the
// session length, so the newest 20 messages are the same text for every N.
type Json = null | boolean | number | string | Json[] | { [key: string]: Json };
export type HistoryMessage = { [key: string]: Json };

const LOREM =
  "lorem ipsum dolor sit amet consectetur adipiscing elit sed do eiusmod tempor incididunt ut labore et dolore magna aliqua enim ad minim veniam quis nostrud exercitation ullamco laboris nisi aliquip ex ea commodo consequat duis aute irure in reprehenderit voluptate velit esse cillum fugiat nulla pariatur excepteur sint occaecat cupidatat non proident sunt culpa qui officia deserunt mollit anim id est laborum".split(
    " ",
  );

function mulberry32(seed: number): () => number {
  let state = seed >>> 0;
  return () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let mixed = state;
    mixed = Math.imul(mixed ^ (mixed >>> 15), mixed | 1);
    mixed ^= mixed + Math.imul(mixed ^ (mixed >>> 7), mixed | 61);
    return ((mixed ^ (mixed >>> 14)) >>> 0) / 4294967296;
  };
}

// Assistant text size in bytes: log-linear between these quantile points.
// Targets from the brief: median about 170 B, 90th percentile about 2.1 KB, 99th about 4.3 KB.
const TEXT_QUANTILES: ReadonlyArray<readonly [number, number]> = [
  [0, 24],
  [0.5, 170],
  [0.9, 2100],
  [0.99, 4300],
  [1, 8000],
];
export function assistantTextBytes(uniform: number): number {
  for (let index = 1; index < TEXT_QUANTILES.length; index++) {
    const [highQuantile, highBytes] = TEXT_QUANTILES[index]!;
    const [lowQuantile, lowBytes] = TEXT_QUANTILES[index - 1]!;
    if (uniform <= highQuantile) {
      const fraction = (uniform - lowQuantile) / (highQuantile - lowQuantile);
      return Math.round(Math.exp(Math.log(lowBytes) + fraction * (Math.log(highBytes) - Math.log(lowBytes))));
    }
  }
  return 8000;
}

function loremText(random: () => number, bytes: number, sentenceWords = 12): string {
  const words: string[] = [];
  let length = 0;
  let inSentence = 0;
  while (length < bytes) {
    let word = LOREM[Math.floor(random() * LOREM.length)]!;
    if (inSentence === 0) word = word[0]!.toUpperCase() + word.slice(1);
    inSentence++;
    if (inSentence >= sentenceWords) {
      word += ".";
      inSentence = 0;
    }
    words.push(word);
    length += word.length + 1;
  }
  return words.join(" ").slice(0, Math.max(1, bytes));
}

// Tool output: numbered lines of filler, so every stored output is a distinct flat string.
function toolOutput(random: () => number, bytes: number, absoluteIndex: number): string {
  const lines: string[] = [];
  let length = 0;
  let line = 0;
  while (length < bytes) {
    const text = `out ${String(absoluteIndex).padStart(7, "0")}:${line++} ${loremText(random, 40 + Math.floor(random() * 60), 99)}`;
    lines.push(text);
    length += text.length + 1;
  }
  return lines.join("\n").slice(0, bytes);
}

export const historyMarker = (absoluteIndex: number): string => `h${String(absoluteIndex).padStart(7, "0")}z`;
export const historyMessageID = (absoluteIndex: number): string =>
  `msg_${String(absoluteIndex).padStart(7, "0")}_${absoluteIndex % 2 === 0 ? "user" : "asst"}`;
export const historyIndexOfID = (id: string): number | undefined => {
  const match = /^msg_(\d{7})_(user|asst)$/.exec(id);
  return match ? Number(match[1]) : undefined;
};

export interface HistorySpec {
  readonly count: number;
  readonly seed: number;
  /** "eager": every message is built at startup and held. "lazy": built when a page asks for it. */
  readonly mode: "eager" | "lazy";
}

export interface History {
  readonly count: number;
  readonly buildMs: number;
  at(absoluteIndex: number): HistoryMessage;
  /** Realised size statistics over every message (eager) or the newest 2,000 (lazy). */
  stats(): Record<string, number>;
}

const model = { id: "fixture", providerID: "fixture" };
const tokens = { input: 2500, output: 500, reasoning: 100, cache: { read: 1000, write: 0 } };

export function createHistory(spec: HistorySpec, now: number): History {
  const build = (absoluteIndex: number): HistoryMessage => {
    // Even index = user, odd index = assistant. fromEnd 0 is the newest message.
    const fromEnd = spec.count - 1 - absoluteIndex;
    const random = mulberry32(spec.seed * 1_000_003 + fromEnd * 7919);
    const created = now - 60_000 - fromEnd * 30_000;
    const marker = historyMarker(absoluteIndex);
    if (absoluteIndex % 2 === 0) {
      const text = `${loremText(random, 20 + Math.floor(random() * 180))} ${marker}`;
      return { id: historyMessageID(absoluteIndex), type: "user", text, time: { created } };
    }
    const bytes = assistantTextBytes(random());
    const text = `${loremText(random, Math.max(1, bytes - marker.length - 1))} ${marker}`;
    const content: Json[] = [{ type: "text", text }];
    // Every third assistant message (counted from the newest, starting at the second) has one finished tool.
    const assistantFromEnd = Math.floor(fromEnd / 2);
    if (assistantFromEnd % 3 === 1) {
      const outputBytes = 1024 + Math.floor(random() * 49 * 1024);
      content.push({
        type: "tool",
        id: `call_${String(absoluteIndex).padStart(7, "0")}`,
        name: "shell",
        executed: false,
        state: {
          status: "completed",
          input: { command: `echo run ${String(absoluteIndex).padStart(7, "0")}`, description: "Synthetic command" },
          content: [{ type: "text", text: toolOutput(random, outputBytes, absoluteIndex) }],
          metadata: { status: "exited", truncated: false, exit: 0 },
        },
        time: { created: created + 1000, ran: created + 2000, completed: created + 3000 },
      });
    }
    return {
      id: historyMessageID(absoluteIndex),
      type: "assistant",
      agent: "fixture",
      model,
      content,
      finish: "stop",
      cost: 0.01,
      tokens,
      time: { created, completed: created + 5000 },
    };
  };

  const started = performance.now();
  const held = spec.mode === "eager" ? Array.from({ length: spec.count }, (_, index) => build(index)) : undefined;
  const buildMs = performance.now() - started;
  const at = (absoluteIndex: number): HistoryMessage => held?.[absoluteIndex] ?? build(absoluteIndex);

  return {
    count: spec.count,
    buildMs,
    at,
    stats() {
      const first = held ? 0 : Math.max(0, spec.count - 2000);
      const textBytes: number[] = [];
      const toolBytes: number[] = [];
      let total = 0;
      for (let index = first; index < spec.count; index++) {
        const message = at(index);
        total += JSON.stringify(message).length;
        if (message.type !== "assistant") continue;
        for (const part of message.content as { [key: string]: Json }[]) {
          if (part.type === "text") textBytes.push((part.text as string).length);
          if (part.type === "tool") {
            const state = part.state as { content: { text: string }[] };
            toolBytes.push(state.content[0]!.text.length);
          }
        }
      }
      textBytes.sort((a, b) => a - b);
      toolBytes.sort((a, b) => a - b);
      const quantile = (sorted: number[], q: number) => sorted[Math.min(sorted.length - 1, Math.floor(q * sorted.length))] ?? 0;
      return {
        messagesMeasured: spec.count - first,
        jsonBytes: total,
        assistantTextP50: quantile(textBytes, 0.5),
        assistantTextP90: quantile(textBytes, 0.9),
        assistantTextP99: quantile(textBytes, 0.99),
        toolRows: toolBytes.length,
        toolOutputMin: toolBytes[0] ?? 0,
        toolOutputP50: quantile(toolBytes, 0.5),
        toolOutputMax: toolBytes.at(-1) ?? 0,
      };
    },
  };
}
