/** Compare deployed client contracts with the candidate without executing checkout code. */
import { execFileSync } from "node:child_process";
import { resolve } from "node:path";
import { parseArgs } from "node:util";
import { parse } from "smol-toml";
import { z } from "zod";

const commit = z.string().regex(/^(?!0{40}$)[a-f0-9]{40}$/u, "expected a full commit hash");
const inputs = z.strictObject({
  router: commit,
  gateway: commit,
  switchboard: commit,
  gatewayDir: z.string().min(1),
  switchboardDir: z.string().min(1),
});
const lockfile = z.object({
  package: z.array(z.object({ name: z.string(), source: z.string().optional() })),
});
const vector = z.object({
  kind: z.literal("centralCallReply"),
  result: z.object({
    kind: z.literal("answered"),
    reply: z.object({
      call: z.literal("listPersonSessions"),
      envelope: z.object({
        body: z.object({
          sessions: z.tuple([
            z.object({
              agentProgram: z.strictObject({
                custom: z.strictObject({ id: z.literal("my-agent"), name: z.literal("My agent") }),
              }),
            }),
            z.object({ agentProgram: z.literal("claude") }),
          ]),
        }),
      }),
    }),
  }),
});
const root = resolve(import.meta.dirname, "../..");
const producer = "crates/central-link-protocol/contracts/central-person-link.ts";
const reply = "crates/central-link-protocol/contracts/person-session-list-reply.json";
const consumer = "packages/sign-in-core/src/person-link/generated/central-person-link.gen.ts";
type ReadCommit = (directory: string, revision: string, path: string) => string;
const readCommit: ReadCommit = (directory, revision, path) =>
  execFileSync("git", ["-C", directory, "show", revision + ":" + path], {
    encoding: "utf8",
    maxBuffer: 8 * 1024 * 1024,
  });

function gatewayPin(text: string): string {
  const packages = lockfile.parse(parse(text)).package;
  const pins = new Set<string>();
  for (const name of ["central-link-protocol", "fleet-identity-protocol"]) {
    const matches = packages.filter((pkg) => pkg.name === name);
    const source = matches[0]?.source;
    const git = source?.match(
      /^git\+https:\/\/github\.com\/(?:agentswitchboard|agent-collaboration)\/agent-collaboration(?:\.git)?\?rev=[a-f0-9]+#([a-f0-9]{40})$/u,
    );
    if (matches.length !== 1 || !git) throw Error("missing or ambiguous gateway pin for " + name);
    pins.add(commit.parse(git[1]));
  }
  if (pins.size !== 1) throw Error("gateway pins disagree");
  return commit.parse([...pins][0]);
}

function requireSessionProgram(contract: string, client: string): void {
  const definitions = contract.replace(/\/\*[\s\S]*?\*\/|\/\/[^\n]*/gu, "");
  const summary =
    /export type PersonSessionSummary(?:_Serialize)?\s*=\s*\{([^}]*)\}/u.exec(definitions)?.[1] ??
    "";
  const target = /\bagentProgram\s*:\s*(AgentProgram(?:_Serialize)?)\b/u.exec(summary)?.[1];
  const definition = definitions
    .split(/\bexport type\s+/u)
    .find((line) => line.split("=", 1)[0]?.trim() === target);
  const custom = /\bcustom\s*:\s*\{([^}]*)\}/u.exec(definition ?? "")?.[1] ?? "";
  if (
    !/\bid\s*:\s*(?:CustomAgentId(?:_Serialize)?|string)\b/u.test(custom) ||
    !/\bname\s*:\s*(?:CustomAgentName(?:_Serialize)?|string)\b/u.test(custom)
  ) {
    throw Error(client + " contract lacks custom session programs");
  }
}

export function checkCustomAgentContract(raw: unknown, read: ReadCommit = readCommit): string {
  const options = inputs.parse(raw);
  const candidate = read(root, options.router, producer);
  const specimen = read(root, options.router, reply);
  vector.parse(JSON.parse(specimen));
  requireSessionProgram(candidate, "Central");
  requireSessionProgram(read(options.switchboardDir, options.switchboard, consumer), "Switchboard");
  const pinned = gatewayPin(read(options.gatewayDir, options.gateway, "Cargo.lock"));
  requireSessionProgram(read(root, pinned, producer), "Gateway");
  return pinned;
}

if (import.meta.main) {
  try {
    const { values } = parseArgs({
      options: {
        router: { type: "string" },
        gateway: { type: "string" },
        switchboard: { type: "string" },
        gatewayDir: { type: "string" },
        switchboardDir: { type: "string" },
      },
    });
    const pin = checkCustomAgentContract(values);
    console.log("All three session contracts support custom agents. Gateway Router pin " + pin);
  } catch (error) {
    console.error(error instanceof Error ? error.message : "Cannot verify client contracts");
    process.exitCode = 1;
  }
}
