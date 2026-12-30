import { createHmac, randomBytes } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { request } from "node:http";
import { join } from "node:path";
import { z } from "zod";
import { WebSocket } from "ws";
import { requestIdentity } from "../clients/request-identity.ts";
import { runtimeClock } from "../observations/runtime/runtime-plan.ts";
import { readJson } from "../release/release-schemas.ts";
import { awaitFrom, launchProcess } from "./preview-down.ts";
import type { ProcessRecord } from "./preview-schemas.ts";

const answerSeconds = 20;
export const ownerEmail = "owner@preview.invalid";
const audience = (name: string): string => `https://central.preview.invalid/${name}`;
const routerClientId = "22222222-2222-7222-8222-222222222222";

export interface ServerPlan {
  readonly serviceId?: string;
  readonly storage?: string;
  readonly organizationId?: string;
  readonly stateDirectory: string;
  readonly centralPort: number;
  readonly signInPort: number;
  readonly codexRouter: string;
  readonly signInHost: string;
  readonly environment: NodeJS.ProcessEnv;
}

export interface ServerOrigins {
  readonly central: string;
  readonly centralLink: string;
  readonly signIn: string;
}

export function serverOrigins(ports: { centralPort: number; signInPort: number }): ServerOrigins {
  return {
    central: `http://127.0.0.1:${ports.centralPort}`,
    centralLink: `ws://127.0.0.1:${ports.centralPort}`,
    signIn: `http://127.0.0.1:${ports.signInPort}`,
  };
}

function secretsFile(stateDirectory: string): string {
  return join(stateDirectory, "sign-in", "secrets.json");
}

/** In a folder of its own: Central reads a key only from a private file in a private folder. */
function ticketKeyFile(stateDirectory: string): string {
  return join(stateDirectory, "central-keys", "ticket-signing.json");
}

/** The two settings files of one pair; every shared value is written from one place. */
export function serverSettings(plan: ServerPlan): {
  readonly central: Record<string, unknown>;
  readonly signIn: Record<string, unknown>;
} {
  const origins = serverOrigins(plan);
  const centralRoot = join(plan.storage ?? plan.stateDirectory, "central");
  return {
    central: {
      listen: `127.0.0.1:${plan.centralPort}`,
      root: centralRoot,
      ticketSigningKekFile: ticketKeyFile(plan.storage ?? plan.stateDirectory),
      signIn: {
        issuer: origins.signIn,
        allowedWebOrigin: origins.signIn,
        publicOrigin: origins.central,
        audience: audience("identity"),
        adminAudience: audience("admin"),
        webLinkAudience: audience("web-link"),
        cliLinkAudience: audience("cli-link"),
        machineAudience: audience("machine"),
        jwksUrl: `${origins.signIn}/api/auth/jwks`,
        serviceId: plan.serviceId ?? requestIdentity(),
      },
    },
    signIn: {
      stateDirectory: join(plan.storage ?? plan.stateDirectory, "sign-in", "state"),
      centralSocketPath: join(centralRoot, "signin.sock"),
      secretsFile: secretsFile(plan.storage ?? plan.stateDirectory),
      hostname: "127.0.0.1",
      port: plan.signInPort,
      configuration: {
        issuer: origins.signIn,
        mode: "private",
        ownerEmail,
        toolPortalOrigin: "https://portal.preview.invalid",
        managementAudience: "https://portal.preview.invalid/management",
        centralIdentityAudience: audience("identity"),
        centralAdminAudience: audience("admin"),
        centralWebLinkAudience: audience("web-link"),
        centralCliLinkAudience: audience("cli-link"),
        centralWebSocketOrigin: origins.centralLink,
        centralPublicOrigin: origins.central,
        adminPageClientId: "preview-admin-page",
        ownerFleetCliClientId: "preview-owner-fleet-cli",
        ownerCliClientId: "preview-owner-cli",
        ownerCliRedirectUri: "http://127.0.0.1/callback",
        organizationStatementLifetimeSeconds: 10_368_000,
        organizationIds: [plan.organizationId ?? requestIdentity()],
        turnstile: { kind: "disabled-for-staging" },
        stagingVerificationEntry: { kind: "enabled" },
        machineLogin: {
          routerClientId,
          machineAudience: audience("machine"),
          // Sign-in publishes HTTPS links only; the preview Macs dial the same port in cleartext.
          linkUrlTemplate: `https://127.0.0.1:${plan.centralPort}/v1/organizations/{organization_id}/link`,
        },
      },
      google: { clientId: "preview-google" },
      github: { clientId: "preview-github" },
    },
  };
}

function writeServerFiles(plan: ServerPlan): { central: string; signIn: string } {
  const settings = serverSettings(plan);
  const write = (file: string, value: unknown): string => {
    writeFileSync(file, `${JSON.stringify(value, null, 2)}\n`, { mode: 0o600, flag: "wx" });
    return file;
  };
  if (plan.organizationId === undefined) {
    const storage = plan.storage ?? plan.stateDirectory;
    for (const folder of ["central", "central-keys", "sign-in", join("sign-in", "state")])
      mkdirSync(join(storage, folder), { recursive: true, mode: 0o700 });
    const secret = (): string => randomBytes(32).toString("base64url");
    write(secretsFile(plan.storage ?? plan.stateDirectory), {
      secret: secret(),
      stagingVerificationSecret: secret(),
      google: { clientSecret: "preview" },
      github: { clientSecret: "preview" },
    });
    // This run's own key. Central seals the organization's ticket signing keys with it.
    write(ticketKeyFile(plan.storage ?? plan.stateDirectory), [
      { kek_id: requestIdentity(), generation: 1, key_b64url: secret(), role: "write" },
    ]);
  }
  return {
    central: write(join(plan.stateDirectory, "central.jsonc"), settings.central),
    signIn: write(join(plan.stateDirectory, "sign-in.jsonc"), settings.signIn),
  };
}

/** Starts Central, then Sign-in, which needs Central's private socket. */
export async function startServers(
  plan: ServerPlan,
  record: (process: ProcessRecord) => void,
): Promise<ServerOrigins> {
  const files = writeServerFiles(plan);
  const start = async (
    role: string,
    name: string,
    command: readonly [string, ...string[]],
    line: string,
  ): Promise<void> => {
    const log = join(plan.stateDirectory, `${name}.log`);
    const server = await launchProcess({
      role,
      command,
      environment: plan.environment,
      directory: plan.stateDirectory,
      log,
    });
    record(server);
    await awaitFrom({ process: server, log }, `${role} listens`, answerSeconds, () =>
      existsSync(log) && readFileSync(log, "utf8").includes(line) ? true : undefined,
    );
  };
  await start(
    "Central",
    "central",
    [plan.codexRouter, "central", "serve", "--config", files.central],
    "central listening: ",
  );
  await start(
    "Sign-in",
    "sign-in",
    [process.execPath, plan.signInHost, "serve", "--config", files.signIn],
    "sign-in listening: ",
  );
  return serverOrigins(plan);
}

interface HttpAnswer {
  readonly status: number;
  readonly cookies: readonly string[];
  readonly text: string;
}

async function withAnswerDeadline<T>(
  name: string,
  work: (signal: AbortSignal, accept: (reply: T) => void, fail: (error: unknown) => void) => void,
): Promise<T> {
  const reason = `${name}: no answer in ${answerSeconds} s`;
  const deadline = runtimeClock.deadline(answerSeconds * 1000, reason);
  try {
    return await new Promise<T>((resolve, reject) => work(deadline.signal, resolve, reject));
  } finally {
    deadline.release();
  }
}

/** `fetch` adds browser headers, and Sign-in's verification entry refuses a browser. */
function plainRequest(
  url: URL,
  method: "GET" | "POST",
  headers: Readonly<Record<string, string>>,
  body?: string,
): Promise<HttpAnswer> {
  return withAnswerDeadline<HttpAnswer>("Sign-in", (signal, resolve, reject) => {
    const length = body === undefined ? {} : { "content-length": String(Buffer.byteLength(body)) };
    const outgoing = request(
      url,
      { method, agent: false, signal, headers: { ...headers, ...length } },
      (incoming) => {
        const chunks: Buffer[] = [];
        incoming.on("data", (chunk: Buffer) => chunks.push(chunk));
        incoming.once("error", reject);
        incoming.once("end", () =>
          resolve({
            status: incoming.statusCode ?? 0,
            cookies: incoming.headers["set-cookie"] ?? [],
            text: Buffer.concat(chunks).toString("utf8"),
          }),
        );
      },
    );
    outgoing.once("error", reject);
    outgoing.end(body);
  });
}

const ownerSessionSchema = z.strictObject({
  userId: z.uuidv7(),
  organizationId: z.uuidv7().nullable(),
});
const personLinkSchema = z.strictObject({ token: z.string().min(1), url: z.url() });
const secretSchema = z.looseObject({ stagingVerificationSecret: z.string().min(32) });

/** The preview's one person, signed in over loopback with this run's own secret. */
export class PreviewOwner {
  readonly personId: string;
  readonly organizationId: string | null;
  readonly #origin: string;
  readonly #cookie: string;

  private constructor(origin: string, cookie: string, session: z.infer<typeof ownerSessionSchema>) {
    this.#origin = origin;
    this.#cookie = cookie;
    this.personId = session.userId;
    this.organizationId = session.organizationId;
  }

  static async signIn(stateDirectory: string, origin: string): Promise<PreviewOwner> {
    const { stagingVerificationSecret } = readJson(secretsFile(stateDirectory), secretSchema);
    const answer = await plainRequest(
      new URL("/api/staging-verification/owner-session", origin),
      "POST",
      {
        authorization: `Bearer ${stagingVerificationSecret}`,
        "content-type": "application/json",
      },
      "{}",
    );
    if (answer.status !== 200) throw new Error(`the owner's sign-in answered ${answer.status}`);
    const cookie = answer.cookies.map((line) => line.split(";")[0]).join("; ");
    if (cookie === "") throw new Error("the owner's sign-in gave no session");
    return new PreviewOwner(origin, cookie, ownerSessionSchema.parse(JSON.parse(answer.text)));
  }

  async get(path: string): Promise<void> {
    const answer = await plainRequest(new URL(path, this.#origin), "GET", { cookie: this.#cookie });
    if (answer.status !== 200) throw new Error(`${path.split("?")[0]} answered ${answer.status}`);
  }

  async post(path: string, body: unknown): Promise<unknown> {
    const answer = await plainRequest(
      new URL(path, this.#origin),
      "POST",
      {
        cookie: this.#cookie,
        origin: this.#origin,
        "content-type": "application/json",
        "sec-fetch-site": "same-origin",
        "sec-fetch-mode": "cors",
      },
      JSON.stringify(body),
    );
    if (answer.status !== 200) {
      const reason = z.looseObject({ error: z.string() }).safeParse(readableJson(answer.text));
      const words = reason.success ? `: ${reason.data.error}` : "";
      throw new Error(`${path} answered ${answer.status}${words}`);
    }
    return JSON.parse(answer.text);
  }

  /** Opens this person's own link to Central, as the website does. */
  async openLink(organizationId = this.organizationId): Promise<WebSocket> {
    if (organizationId === null) throw new Error("the owner has no organization yet");
    const link = personLinkSchema.parse(
      await this.post(`/api/fleet/organizations/${organizationId}/ws/web-token`, {}),
    );
    const socket = new WebSocket(link.url, ["switchboard.v1", `bearer.${link.token}`], {
      origin: this.#origin,
    });
    await withAnswerDeadline<void>("Central handshake", (signal, resolve, reject) => {
      const abort = () => {
        reject(signal.reason);
        socket.terminate();
      };
      signal.addEventListener("abort", abort, { once: true });
      socket.once("open", resolve);
      socket.once("error", () => reject(new Error("Central did not open the owner's link")));
    });
    return socket;
  }
}

function readableJson(text: string): unknown {
  try {
    return JSON.parse(text);
  } catch {
    return undefined;
  }
}

/** RFC 6238 with the values of an `otpauth://` address. */
export function totpCode(address: string, nowMs: number): string {
  const uri = new URL(address);
  const digits = Number(uri.searchParams.get("digits") ?? 6);
  const period = Number(uri.searchParams.get("period") ?? 30);
  const counter = Buffer.alloc(8);
  counter.writeBigUInt64BE(BigInt(Math.floor(nowMs / 1000 / period)));
  const mac = createHmac("sha1", decodeBase32(uri.searchParams.get("secret") ?? ""))
    .update(counter)
    .digest();
  const offset = mac.readUInt8(mac.length - 1) & 15;
  const value = (mac.readUInt32BE(offset) & 0x7fffffff) % 10 ** digits;
  return String(value).padStart(digits, "0");
}

function decodeBase32(text: string): Buffer {
  const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
  const bytes: number[] = [];
  let bits = 0;
  let held = 0;
  for (const letter of text.toUpperCase().replaceAll("=", "")) {
    const value = alphabet.indexOf(letter);
    if (value === -1) throw new Error("not a base32 secret");
    held = (held << 5) | value;
    bits += 5;
    if (bits < 8) continue;
    bits -= 8;
    bytes.push((held >> bits) & 255);
    held &= (1 << bits) - 1;
  }
  if (bytes.length === 0) throw new Error("an empty secret");
  return Buffer.from(bytes);
}

const linkMessage = z.strictObject({
  call: z.string(),
  envelope: z.strictObject({ target: z.string(), body: z.unknown() }),
});
const linkReplySchema = z.strictObject({
  kind: z.literal("centralCallReply"),
  correlationId: z.string(),
  result: z.discriminatedUnion("kind", [
    z.strictObject({ kind: z.literal("answered"), reply: linkMessage }),
    z.strictObject({
      kind: z.literal("refused"),
      reason: z.looseObject({ kind: z.string() }),
    }),
  ]),
});

/** One call on one open link. Central answers the calls of a link in order. */
export class CentralLink {
  readonly organizationId: string;
  readonly #socket: WebSocket;

  constructor(organizationId: string, socket: WebSocket) {
    this.organizationId = organizationId;
    this.#socket = socket;
  }

  static async open(owner: PreviewOwner, organizationId: string): Promise<CentralLink> {
    return new CentralLink(organizationId, await owner.openLink(organizationId));
  }

  close(): void {
    this.#socket.close();
  }

  async call<Answer>(name: string, body: object, answer: z.ZodType<Answer>): Promise<Answer> {
    const correlationId = requestIdentity();
    const reply = await this.#nextText(
      name,
      JSON.stringify({
        kind: "callCentral",
        correlationId,
        request: { call: name, envelope: { target: this.organizationId, body } },
      }),
    );
    const frame = linkReplySchema.parse(JSON.parse(reply));
    if (frame.correlationId !== correlationId) throw new Error(`${name}: another call's answer`);
    if (frame.result.kind === "refused")
      throw new Error(`Central refused ${name}: ${frame.result.reason.kind}`);
    if (frame.result.reply.call !== name) throw new Error(`${name}: another call's answer`);
    return answer.parse(frame.result.reply.envelope.body);
  }

  #nextText(name: string, requestText: string): Promise<string> {
    return withAnswerDeadline<string>(name, (signal, resolve, reject) => {
      const settle = (action: () => void): void => {
        signal.removeEventListener("abort", abort);
        this.#socket.off("message", onMessage);
        this.#socket.off("close", onClose);
        action();
      };
      const onMessage = (data: WebSocket.RawData): void =>
        settle(() => resolve(Buffer.isBuffer(data) ? data.toString("utf8") : ""));
      const onClose = (code: number): void =>
        settle(() => reject(new Error(`${name}: Central closed the link (${code})`)));
      const abort = () => {
        settle(() => reject(signal.reason));
        this.#socket.terminate();
      };
      signal.addEventListener("abort", abort, { once: true });
      this.#socket.on("message", onMessage);
      this.#socket.on("close", onClose);
      try {
        this.#socket.send(requestText);
      } catch (error) {
        settle(() => reject(error));
      }
    });
  }
}

const totpSetupSchema = z.looseObject({ totpURI: z.string().startsWith("otpauth://") });
const createdOrganizationSchema = z.looseObject({ id: z.uuidv7() });
const createdWorkspaceSchema = z.looseObject({
  result: z.literal("created"),
  workspace: z.looseObject({ workspaceId: z.uuidv7() }),
});

export interface OwnerAndWorkspace {
  readonly owner: PreviewOwner;
  readonly link: CentralLink;
  readonly workspaceId: string;
}

/** The owner's first day: a second factor, an organization and a workspace. */
export async function createOwnerWorkspace(
  stateDirectory: string,
  origins: ServerOrigins,
): Promise<OwnerAndWorkspace> {
  const newcomer = await PreviewOwner.signIn(stateDirectory, origins.signIn);
  const setup = totpSetupSchema.parse(
    await newcomer.post("/api/auth/two-factor/enable", { method: "totp" }),
  );
  await newcomer.post("/api/auth/two-factor/verify-totp", {
    code: totpCode(setup.totpURI, runtimeClock.wallNow()),
  });
  // A session keeps the standing it began with, so each step that changes it signs in again.
  const founder = await PreviewOwner.signIn(stateDirectory, origins.signIn);
  const { id } = createdOrganizationSchema.parse(
    await founder.post("/api/auth/organization/create", { name: "Preview", slug: "preview" }),
  );
  const owner = await PreviewOwner.signIn(stateDirectory, origins.signIn);
  if (owner.organizationId !== id) throw new Error("the new organization is not the owner's");
  return createWorkspace(owner, id, "Preview");
}

export async function createWorkspace(
  owner: PreviewOwner,
  id: string,
  name: string,
): Promise<OwnerAndWorkspace> {
  if (owner.organizationId !== id) throw new Error("unexpected preview organization");
  const link = await CentralLink.open(owner, id);
  try {
    const { workspace } = await link.call(
      "createOrganizationWorkspace",
      { operationId: requestIdentity(), name, description: "One preview run." },
      createdWorkspaceSchema,
    );
    return { owner, link, workspaceId: workspace.workspaceId };
  } catch (error) {
    link.close();
    throw error;
  }
}

export async function approveDeviceCode(
  owner: PreviewOwner,
  userCode: string,
  workspaceId: string,
): Promise<void> {
  // Opening the page is what binds the code to this person.
  await owner.get(`/api/auth/device?user_code=${encodeURIComponent(userCode)}`);
  await owner.post("/api/auth/machine-login/approve", {
    userCode,
    allowedWorkspaces: [workspaceId],
  });
}

const decidedSchema = z.looseObject({ result: z.literal("decided") });

export async function approveSessionAdmission(
  link: CentralLink,
  approvalId: string,
): Promise<void> {
  await link.call(
    "personSessionApproval",
    {
      operation: "decideSessionApproval",
      operationId: requestIdentity(),
      approvalId,
      decision: "approve",
    },
    decidedSchema,
  );
}

const machinesSchema = z.looseObject({
  machines: z.array(
    z.looseObject({
      machineId: z.uuidv7(),
      label: z.string(),
      presence: z.looseObject({ kind: z.enum(["connected", "offline", "unknown"]) }),
    }),
  ),
});
export type OrganizationMachine = z.infer<typeof machinesSchema>["machines"][number];

export async function listOrganizationMachines(link: CentralLink): Promise<OrganizationMachine[]> {
  const { machines } = await link.call(
    "listOrganizationMachines",
    { operationId: requestIdentity(), stateFilter: "active" },
    machinesSchema,
  );
  return machines;
}

const signingKeysSchema = z.looseObject({
  result: z.literal("listed"),
  nowMs: z.int(),
  keys: z.array(
    z.looseObject({
      lifecycle: z.enum(["staged", "active", "grace", "retired", "revoked"]),
      earliestActivateAtMs: z.int().nullable(),
    }),
  ),
});
export type SigningKeys = z.infer<typeof signingKeysSchema>;

/**
 * How long Central will still refuse to issue a session ticket. A signing key must be known to
 * its readers for ten minutes before it signs, and a preview's Central is always a new one.
 */
export function millisecondsUntilTickets({ nowMs, keys }: SigningKeys): number {
  if (keys.some((key) => key.lifecycle === "active")) return 0;
  const starts = keys.flatMap((key) =>
    key.lifecycle === "staged" && key.earliestActivateAtMs !== null
      ? [key.earliestActivateAtMs]
      : [],
  );
  if (starts.length === 0) throw new Error("Central has no ticket signing key to wait for");
  return Math.max(0, Math.min(...starts) - nowMs);
}

export function readSigningKeys(link: CentralLink): Promise<SigningKeys> {
  return link.call("organizationTicketSigningKeys", { operation: "list" }, signingKeysSchema);
}
