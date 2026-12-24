import {
  closeSync,
  constants,
  fstatSync,
  lstatSync,
  openSync,
  readFileSync,
  readdirSync,
  readSync,
} from "node:fs";
import { extname, join, resolve } from "node:path";
import { parseArgs } from "node:util";

export type HygieneFindingCategory =
  | "cloudflareToken"
  | "bearerOrJwt"
  | "sessionCookie"
  | "vaultOrSigningSecret"
  | "authenticatorSeed"
  | "privateStagingIdentifier"
  | "localHomePath";

export interface HygieneFinding {
  readonly file: string;
  readonly line: number;
  readonly category: HygieneFindingCategory;
  readonly ruleId: string;
}
export interface StagingHygieneOptions {
  readonly privateIdentifiers?: readonly string[];
  readonly excludeRelativePaths?: readonly string[];
  readonly maxFileBytes?: number;
}
export interface StagingHygieneReport {
  readonly ok: boolean;
  readonly filesScanned: number;
  readonly skippedSymlinks: number;
  readonly skippedBinary: number;
  readonly findings: readonly HygieneFinding[];
}

export interface StagingHygieneRootReceipt {
  readonly rootIndex: number;
  readonly ok: boolean;
  readonly filesScanned: number;
  readonly skippedSymlinks: number;
  readonly skippedBinary: number;
  readonly findingCount: number;
}
export interface MultiRootStagingHygieneReport extends StagingHygieneReport {
  readonly roots: readonly StagingHygieneRootReceipt[];
}

type Detector = (line: string, onValue?: (value: string) => void) => boolean;
type Rule = readonly [HygieneFindingCategory, string, Detector];

function matches(pattern: RegExp): Detector {
  return (line, onValue): boolean => {
    const match = pattern.exec(line);
    if (!match) return false;
    onValue?.(match[1] ?? match[0]);
    return true;
  };
}
const neutral = /^(?:<[^>]*>|redacted|null|placeholder|example|unused|none|false|true|0)$/i;
function assignment(key: RegExp, min = 1): Detector {
  const expression = new RegExp(key.source + String.raw`\s*["']?(<[^>]*>|[^\s"',;}\]]+)`, "gi");
  return (line, onValue): boolean => {
    let found = false;
    for (const match of line.matchAll(expression)) {
      const value = match[1];
      if (value && value.length >= min && !neutral.test(value)) {
        onValue?.(value);
        found = true;
      }
    }
    return found;
  };
}
const cookieValue = assignment(
  /(?:__Host-[\w.-]*|__Secure-[\w.-]*|CF_Authorization|sb_session|switchboard_session|session_id)\s*=/,
  6,
);
const rules: readonly Rule[] = [
  [
    "cloudflareToken",
    "cf-api-token-assignment",
    assignment(
      /\b(?:CF_API_TOKEN|CLOUDFLARE_API_TOKEN|CF_ACCESS_CLIENT_SECRET|CF-Access-Client-Secret|cf-access-token|X-Auth-Key)["']?\s*[:=]/,
      8,
    ),
  ],
  [
    "bearerOrJwt",
    "authorization-bearer",
    assignment(/\bAuthorization["']?\s*[:=]\s*["']?Bearer\s+/, 12),
  ],
  ["bearerOrJwt", "raw-jwt", matches(/eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}/)],
  [
    "sessionCookie",
    "cookie-secret-header",
    (line, onValue): boolean =>
      /\b(?:Set-)?Cookie["']?\s*:/i.test(line) && cookieValue(line, onValue),
  ],
  ["vaultOrSigningSecret", "pem-private-key", matches(/-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----/)],
  [
    "vaultOrSigningSecret",
    "vault-kek-env",
    assignment(
      /\b(?:ROOT_KEK_RING|MCP_VAULT_KEKS|SIGNING_PRIVATE_KEY|KEY_ENCRYPTION_KEY)["']?\s*[:=]/,
    ),
  ],
  [
    "vaultOrSigningSecret",
    "capability-token",
    matches(/\b(?:osv1|osv2|pcv1|pcv2)\.[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\b/),
  ],
  [
    "vaultOrSigningSecret",
    "provider-secret-prefix",
    matches(/\b(?:sb_pat_|ghp_|gho_|github_pat_|sk-live-|sk-ant-|sk-proj-)[A-Za-z0-9_-]{12,}\b/),
  ],
  [
    "vaultOrSigningSecret",
    "secret-field-value",
    assignment(
      /\b(?:client_secret|refresh_token|access_token|private_key|wrapped_org_key_ciphertext|vault_secret)["']?\s*[:=]/,
      8,
    ),
  ],
  [
    "authenticatorSeed",
    "otpauth-uri",
    matches(/otpauth:\/\/(?:totp|hotp)\/[^\s"']*secret=([A-Z2-7]{8,})/i),
  ],
  [
    "authenticatorSeed",
    "authenticator-seed-assignment",
    assignment(
      /\b(?:TOTP_SECRET|AUTHENTICATOR_SEED|WEBAUTHN_SEED|OTP_SEED|RECOVERY_CODES)["']?\s*[:=]/,
    ),
  ],
  [
    "privateStagingIdentifier",
    "concrete-workers-dev-host",
    matches(/(?<![<*a-z0-9.-])[a-z0-9][a-z0-9.-]*\.workers\.dev\b/i),
  ],
  [
    "privateStagingIdentifier",
    "concrete-tailnet-host",
    matches(/(?<![<*a-z0-9.-])[a-z0-9][a-z0-9-]*\.[a-z0-9-]+\.ts\.net\b/i),
  ],
  [
    "privateStagingIdentifier",
    "cloudflare-account-id-hex",
    matches(/(?:\/accounts\/|account[_-]?id["']?\s*[:=]\s*["']?)([0-9a-f]{32})\b/i),
  ],
  ["localHomePath", "unix-home-path", matches(/\/(?:Users|home)\/[A-Za-z0-9._-]+\//)],
  ["localHomePath", "windows-home-path", matches(/[A-Za-z]:\\+Users\\+[A-Za-z0-9._-]+\\+/i)],
];

export function scanTextForStagingLeaks(
  relativePath: string,
  text: string,
  options: StagingHygieneOptions = {},
): HygieneFinding[] {
  const identifiers = (options.privateIdentifiers ?? [])
    .map((value): string => value.trim().toLowerCase())
    .filter((value): boolean => value.length >= 4);
  const detectors: Rule[] = [...rules];
  if (identifiers.length)
    detectors.push([
      "privateStagingIdentifier",
      "declared-private-identifier",
      (line): boolean => {
        const lower = line.toLowerCase();
        return identifiers.some((identifier): boolean => lower.includes(identifier));
      },
    ]);
  let sensitivePath = detectors.some(([, , detect]): boolean => detect(relativePath));
  function checkFilename(value: string): void {
    if (relativePath.includes(value)) sensitivePath = true;
  }
  const findings: HygieneFinding[] = [];
  for (const [index, line] of text.split(/\r?\n/).entries()) {
    for (const [category, ruleId, detect] of detectors) {
      if (detect(line, checkFilename))
        findings.push({ file: relativePath, line: index + 1, category, ruleId });
    }
  }
  return sensitivePath
    ? findings.map((finding): HygieneFinding => ({ ...finding, file: "<redacted>" }))
    : findings;
}

const binaryExtensions = new Set([
  ".png",
  ".jpg",
  ".jpeg",
  ".gif",
  ".webp",
  ".ico",
  ".wasm",
  ".tgz",
  ".gz",
  ".zip",
  ".sqlite",
  ".db",
  ".pdf",
]);

function readText(path: string, maxBytes: number): string | undefined {
  const descriptor = openSync(path, constants.O_RDONLY | constants.O_NOFOLLOW);
  try {
    const { size } = fstatSync(descriptor);
    const chunks: Buffer[] = [];
    let length = 0;
    while (length < size) {
      const chunk = Buffer.alloc(Math.min(65536, size - length));
      const bytes = readSync(descriptor, chunk);
      if (bytes === 0) throw new Error("Incomplete artifact");
      const data = chunk.subarray(0, bytes);
      if (data.includes(0)) return undefined;
      if (size <= maxBytes) chunks.push(data);
      length += bytes;
    }
    if (size > maxBytes) throw new Error("Artifact exceeds scan limit");
    return Buffer.concat(chunks).toString("utf8");
  } finally {
    closeSync(descriptor);
  }
}
export function sweepStagingArtifacts(
  rootDir: string,
  options: StagingHygieneOptions = {},
): StagingHygieneReport {
  const root = resolve(rootDir);
  if (!rootDir.trim() || !lstatSync(root).isDirectory())
    throw new Error("Artifact directory required");
  const maxBytes = options.maxFileBytes ?? 10 * 1024 * 1024;
  if (!Number.isSafeInteger(maxBytes) || maxBytes < 0) throw new Error("Invalid scan limit");
  const excluded = new Set(options.excludeRelativePaths);
  const files: string[] = [];
  let skippedSymlinks = 0;
  let skippedBinary = 0;
  function visit(directory: string): void {
    for (const name of readdirSync(join(root, directory))) {
      const relative = directory ? directory + "/" + name : name;
      if (excluded.has(relative)) continue;
      const stat = lstatSync(join(root, relative));
      if (stat.isSymbolicLink()) skippedSymlinks++;
      else if (stat.isDirectory()) {
        if (name !== ".git" && name !== "node_modules") visit(relative);
      } else if (stat.isFile()) {
        if (binaryExtensions.has(extname(name).toLowerCase())) skippedBinary++;
        else files.push(relative);
      }
    }
  }
  visit("");
  const findings: HygieneFinding[] = [];
  let filesScanned = 0;
  for (const file of files.sort()) {
    const text = readText(join(root, file), maxBytes);
    if (text === undefined) {
      skippedBinary++;
      continue;
    }
    filesScanned++;
    for (const finding of scanTextForStagingLeaks(file, text, options)) findings.push(finding);
  }
  return {
    ok: filesScanned > 0 && !findings.length,
    filesScanned,
    skippedSymlinks,
    skippedBinary,
    findings,
  };
}

export function sweepStagingArtifactRoots(
  rootDirs: readonly string[],
  options: StagingHygieneOptions = {},
): MultiRootStagingHygieneReport {
  if (rootDirs.length === 0) throw new Error("Root required");
  const reports = rootDirs.map((root): StagingHygieneReport =>
    sweepStagingArtifacts(root, options),
  );
  return {
    ok: reports.length > 0 && reports.every((item): boolean => item.ok),
    filesScanned: reports.reduce((sum, item): number => sum + item.filesScanned, 0),
    skippedSymlinks: reports.reduce((sum, item): number => sum + item.skippedSymlinks, 0),
    skippedBinary: reports.reduce((sum, item): number => sum + item.skippedBinary, 0),
    findings: reports.flatMap((item): readonly HygieneFinding[] => item.findings),
    roots: reports.map((item, rootIndex): StagingHygieneRootReceipt => ({
      rootIndex,
      ok: item.ok,
      filesScanned: item.filesScanned,
      skippedSymlinks: item.skippedSymlinks,
      skippedBinary: item.skippedBinary,
      findingCount: item.findings.length,
    })),
  };
}

function runSweep(): number {
  const { values } = parseArgs({
    options: {
      root: { type: "string", multiple: true },
      "private-identifiers-file": { type: "string" },
      json: { type: "boolean" },
    },
  });
  if (!values.root?.length) throw new Error("Root required");
  const path = values["private-identifiers-file"];
  const privateIdentifiers =
    path === undefined
      ? []
      : readFileSync(path, "utf8")
          .split(/\r?\n/)
          .map((line): string => line.trim())
          .filter((line): boolean => line !== "" && !line.startsWith("#"));
  const report = sweepStagingArtifactRoots(values.root, { privateIdentifiers });
  if (values.json) console.log(JSON.stringify(report));
  else {
    for (const finding of report.findings)
      console.log(finding.file, finding.line, finding.category, finding.ruleId);
    for (const root of report.roots) {
      if (root.filesScanned === 0)
        console.log(`Root ${root.rootIndex} uncovered (0 files scanned)`);
    }
    console.log(
      `Roots ${report.roots.length}  Files scanned ${report.filesScanned}  Skipped binary ${report.skippedBinary}  Findings ${report.findings.length}`,
    );
  }
  return report.ok ? 0 : report.findings.length > 0 ? 1 : 2;
}
if (import.meta.main) {
  try {
    process.exitCode = runSweep();
  } catch {
    console.error("Unable to scan staging artifacts");
    process.exitCode = 2;
  }
}
