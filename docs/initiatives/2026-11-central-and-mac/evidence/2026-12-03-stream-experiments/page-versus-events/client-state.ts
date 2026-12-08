// Drives the vendored OpenCode client data layer (V/client/src/solid/data.ts, createData) headless:
// the real page loader and the real event reducer, with a fake fetch and a fake event source.
// Must run with `bun --conditions=browser` so solid-js resolves to its client build (dist/solid.js and
// store/dist/store.js), the same files the TUI's solid plugin substitutes for the server build.
import { createRoot } from "solid-js";
import { createData } from "/Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages/client/src/solid/data.ts";
import { OpenCode } from "/Users/shravansunder/code/projects/agentswitchboard-tui/vendors/opencode/packages/client/src/promise/index.ts";

export type Json = null | boolean | number | string | Json[] | { [key: string]: Json };
export interface Cut {
  readonly page: Json[];
  readonly inbox: Json[];
  readonly permission?: Json[];
  readonly form?: Json[];
  // Fields of the session record that session events change: agent, model, cost, tokens.
  readonly session?: { [key: string]: Json };
}
export interface Fixture {
  readonly sessionID: string;
  // cuts[i] is what the server would serve after i steps; eventsByCut[i] are the wire events of step i.
  readonly cuts: Cut[];
  readonly eventsByCut: Json[][];
}
export interface Snapshot {
  readonly messages: Json;
  readonly pending: Json;
  readonly permission: Json;
  readonly form: Json;
  readonly status: Json;
  readonly session: Json;
}
export interface Fetch {
  readonly after: number; // steps delivered when the request was made
  readonly path: string;
  readonly served: number; // which cut was served
}

export const UNDEFINED = "«undefined»";

// Deep copy that keeps what JSON.stringify would drop: a key that is present with the value undefined.
export function capture(value: unknown): Json {
  if (value === undefined) return UNDEFINED;
  if (value === null || typeof value !== "object") return value as Json;
  if (Array.isArray(value)) return value.map(capture);
  return Object.fromEntries(Object.keys(value).map((key) => [key, capture((value as Record<string, unknown>)[key])]));
}

const tick = () => new Promise<void>((resolve) => setTimeout(resolve, 0));
export async function flush(): Promise<void> {
  for (let i = 0; i < 4; i++) await tick();
}

/**
 * Open the session from cuts[start] (page + inbox + permission + form, as the TUI does on open:
 * V/tui/src/routes/session/rows.ts:126-128), then deliver the events of steps start..end-1.
 * Returns the state after the load and after every step. A refetch the client makes on its own
 * is served from the cut matching the steps delivered so far, and is logged.
 */
export async function deliver(
  fixture: Fixture,
  start: number,
  end: number,
  options: { readonly settleBetweenSteps?: boolean } = {},
): Promise<{ snapshots: Snapshot[]; fetches: Fetch[] }> {
  const { sessionID } = fixture;
  let delivered = start;
  const fetches: Fetch[] = [];
  const base = "/api/session/" + sessionID;
  const api = OpenCode.make({
    baseUrl: "http://opencode.local",
    fetch: (async (input: Request | string | URL, init?: RequestInit) => {
      const request = input instanceof Request ? input : new Request(input, init);
      const url = new URL(request.url);
      const cut = fixture.cuts[delivered]!;
      fetches.push({ after: delivered, path: request.method + " " + url.pathname + url.search, served: delivered });
      if (url.pathname === base + "/message") return Response.json({ data: cut.page.toReversed(), cursor: {} });
      if (url.pathname === base)
        return Response.json({
          data: {
            id: sessionID,
            projectID: "prj_agree",
            location: { directory: "/synthetic" },
            title: "agreement",
            cost: 0,
            tokens: { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } },
            time: { created: 1_799_999_000_000, updated: 1_799_999_000_000 },
            ...cut.session,
          },
        });
      if (url.pathname.startsWith(base + "/message/")) {
        const found = cut.page.find((item) => (item as { id: string }).id === url.pathname.slice((base + "/message/").length));
        return found ? Response.json({ data: found }) : Response.json({ _tag: "MessageNotFoundError", message: "unknown" }, { status: 404 });
      }
      if (url.pathname === base + "/inbox") return Response.json({ data: cut.inbox });
      if (url.pathname === base + "/permission") return Response.json({ data: cut.permission ?? [] });
      if (url.pathname === base + "/form") return Response.json({ data: cut.form ?? [] });
      return Response.json({ _tag: "NotFound", message: "not served by the experiment: " + url.pathname }, { status: 404 });
    }) as typeof fetch,
  });
  const listeners = new Set<(event: { name: string; details: Json }) => void>();
  const errors: unknown[] = [];
  const setup = createRoot((dispose) => ({
    data: createData({
      api: () => api,
      directory: "/synthetic",
      event: {
        on: () => () => {},
        listen: (handler: any) => {
          listeners.add(handler);
          return () => listeners.delete(handler);
        },
      } as any,
      onError: (error) => errors.push(error),
    }),
    dispose,
  }));
  const data = setup.data;
  const snapshot = (): Snapshot => ({
    messages: capture(data.session.message.list(sessionID)),
    pending: capture(data.session.pending.list(sessionID)),
    permission: capture(data.session.permission.list(sessionID) ?? []),
    form: capture(data.session.form.list(sessionID) ?? []),
    status: data.session.status(sessionID),
    session: capture(
      (({ agent, model, cost, tokens }) => ({ agent, model, cost, tokens }))(
        (data.session.get(sessionID) ?? {}) as Record<string, unknown>,
      ),
    ),
  });
  try {
    await data.session.sync(sessionID);
    // Same start order as the TUI: pending first, then messages, both in flight together.
    const pending = data.session.pending.sync(sessionID);
    const messages = data.session.message.sync(sessionID);
    await Promise.all([pending, messages, data.session.permission.sync(sessionID), data.session.form.sync(sessionID)]);
    await flush();
    const snapshots = [snapshot()];
    for (let step = start; step < end; step++) {
      delivered = step + 1;
      for (const event of fixture.eventsByCut[step]!)
        for (const listener of listeners) listener({ name: (event as { type: string }).type, details: event });
      if (options.settleBetweenSteps !== false) await flush();
      snapshots.push(snapshot());
    }
    await flush();
    if (options.settleBetweenSteps === false) snapshots.push(snapshot());
    if (errors.length > 0) throw new AggregateError(errors, "client data layer reported errors");
    return { snapshots, fetches };
  } finally {
    setup.dispose();
  }
}

export interface Difference {
  readonly path: string;
  readonly left: Json | "«absent»";
  readonly right: Json | "«absent»";
}
const ABSENT = "«absent»";
const label = (value: Json, index: number): string =>
  value && typeof value === "object" && !Array.isArray(value) && typeof value.id === "string"
    ? index + ":" + value.id
    : value && typeof value === "object" && !Array.isArray(value) && typeof value.type === "string"
      ? index + ":" + value.type
      : String(index);

// Every differing leaf, nothing normalised. A whole missing element or key is reported once with its value.
export function diff(left: Json, right: Json, path = ""): Difference[] {
  if (left === right) return [];
  if (Array.isArray(left) && Array.isArray(right)) {
    const out: Difference[] = [];
    const idOf = (item: Json) =>
      item && typeof item === "object" && !Array.isArray(item) && typeof item.id === "string" ? item.id : undefined;
    const leftIDs = left.map(idOf);
    const rightIDs = right.map(idOf);
    const keyed =
      left.length + right.length > 0 &&
      [...leftIDs, ...rightIDs].every((id) => id !== undefined) &&
      new Set(leftIDs).size === leftIDs.length &&
      new Set(rightIDs).size === rightIDs.length;
    if (keyed) {
      // Rows with ids are matched by id, so one missing row is reported once and does not shift the rest.
      // The order of the rows both sides have is compared separately.
      const common = leftIDs.filter((id) => rightIDs.includes(id));
      const rightCommon = rightIDs.filter((id) => leftIDs.includes(id));
      if (common.join("|") !== rightCommon.join("|")) out.push({ path: path + ".«order»", left: common as Json, right: rightCommon as Json });
      for (const [i, id] of leftIDs.entries()) {
        const other = rightIDs.indexOf(id);
        if (other < 0) out.push({ path: path + "[" + id + "]", left: left[i]!, right: ABSENT });
        else out.push(...diff(left[i]!, right[other]!, path + "[" + id + "]"));
      }
      for (const [i, id] of rightIDs.entries()) if (!leftIDs.includes(id)) out.push({ path: path + "[" + id + "]", left: ABSENT, right: right[i]! });
      return out;
    }
    for (let i = 0; i < Math.max(left.length, right.length); i++) {
      const at = path + "[" + label((left[i] ?? right[i])!, i) + "]";
      if (i >= left.length) out.push({ path: at, left: ABSENT, right: right[i]! });
      else if (i >= right.length) out.push({ path: at, left: left[i]!, right: ABSENT });
      else out.push(...diff(left[i]!, right[i]!, at));
    }
    return out;
  }
  if (left && right && typeof left === "object" && typeof right === "object" && !Array.isArray(left) && !Array.isArray(right)) {
    const out: Difference[] = [];
    for (const key of new Set([...Object.keys(left), ...Object.keys(right)])) {
      const at = path + "." + key;
      if (!(key in left)) out.push({ path: at, left: ABSENT, right: right[key]! });
      else if (!(key in right)) out.push({ path: at, left: left[key]!, right: ABSENT });
      else out.push(...diff(left[key]!, right[key]!, at));
    }
    return out;
  }
  return [{ path, left, right }];
}
