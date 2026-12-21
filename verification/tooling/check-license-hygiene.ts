import { lstatSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";

const licensor = "Shravan Sunder, doing business as AskLuna";
const copyrightGrant = `You grant to ${licensor}, and his successors and assigns, a perpetual, worldwide, non-exclusive, royalty-free, irrevocable copyright license to use, reproduce, modify, prepare derivative works of, publicly display, publicly perform, distribute, and sublicense your contributions — including the right to sublicense under any license, including proprietary or commercial licenses.`;
const recipientLimit = `Recipients of software distributed by ${licensor}, receive rights to your contributions strictly under the license applicable to the relevant repository or package.`;
const retainedOwnership = "You retain full copyright ownership of your contributions.";
const patentGrant = `You grant to ${licensor}, and to recipients of software distributed under the applicable repository license, a perpetual, worldwide, non-exclusive, royalty-free, irrevocable patent license to make, have made, use, offer to sell, sell, import, and otherwise transfer your contributions, where such license applies only to patents you own or have the right to license.`;
const assent = `## Contributor License Agreement

By submitting this pull request, I confirm the following:

I have read and agree to the [Contributor License Agreement](/CLA.md). I understand that ${licensor}, needs certain rights from me in order to maintain, distribute, and license Switchboard Agent Collaboration. As a contributor I retain all rights, title and interest in and to my contributions, and by keeping this boilerplate intact I grant those rights as described in the CLA.

<!-- Do not remove or modify the Contributor License Agreement section above.
     Keeping it intact constitutes your agreement. -->`;

const template = ".github/PULL_REQUEST_TEMPLATE.md";
const rubric = ".agents/skills/review-codex-router/references/di-and-pq-cryptography.md";
const requiredFiles = [
  "CLA.md",
  template,
  "CONTRIBUTING.md",
  "THIRD_PARTY_NOTICES.md",
  "providers/claude-acp/package.json",
  "review/package.json",
  "scripts/one-off/package.json",
  "scripts/verification/tui/package.json",
  "verification/package.json",
  rubric,
];
const optionalLicenses = ["LICENSE", "LICENSE-APACHE", "LICENSE-MIT"];
const deferredLicense = "FSL-1.1-ALv2";

function checkAgreement(source: string): string[] {
  const findings: string[] = [];
  const license = source.split("**1. License Grant**")[1]?.split("**2. Patent Grant**")[0] ?? "";
  const patent = source.split("**2. Patent Grant**")[1]?.split("**3. Representations**")[0] ?? "";
  if (!license.includes(copyrightGrant)) findings.push("incorrect copyright grant in section 1");
  if (!license.includes(recipientLimit)) findings.push("missing recipient limitation");
  if (!license.includes(retainedOwnership))
    findings.push("missing retained ownership in section 1");
  if (/and to recipients of software distributed as\b/i.test(license.replace(/\s+/g, " ")))
    findings.push("broad recipient sublicensing in section 1");
  if (!patent.includes(patentGrant)) findings.push("incorrect patent grant in section 2");
  return findings;
}

function checkManifest(source: string): string[] {
  let manifest: unknown;
  try {
    manifest = JSON.parse(source);
  } catch {
    return ["invalid JSON"];
  }
  if (!manifest || typeof manifest !== "object" || Array.isArray(manifest))
    return ["expected a package object"];
  const findings: string[] = [];
  if (!("private" in manifest) || manifest.private !== true)
    findings.push("expected private: true");
  if (!("author" in manifest) || manifest.author !== licensor) findings.push("incorrect author");
  if ("publishConfig" in manifest) findings.push("remove publishConfig");
  if (JSON.stringify(manifest).includes(deferredLicense)) findings.push("premature license stamp");
  return findings;
}

// Check each component before descending so a symlink cannot lead outside the checkout.
function repositoryFile(repoRoot: string, path: string): boolean {
  let current = repoRoot;
  const parts = path.split("/");
  for (const [index, part] of parts.entries()) {
    if (!part || part === "." || part === ".." || part.includes("\\")) return false;
    current = join(current, part);
    const entry = lstatSync(current, { throwIfNoEntry: false });
    if (!entry) return false;
    if (index === parts.length - 1) return entry.isFile();
    if (!entry.isDirectory()) return false;
  }
  return false;
}

const noticeEntries = [
  "CometixTUI",
  "sqlx-cloudflare-do",
  "Bundled Zod",
  "Agent Client Protocol (ACP) Schema",
  "Switchboard contract fixtures",
];

const privateReferences = [
  /\/(?:Users|home)\//i,
  /[A-Za-z]:\\Users\\/i,
  /\b[a-z0-9-]+\.local\b/i,
  /\bhttps?:\/\/admin\.[a-z0-9-]+/i,
  /\b[\da-f]{8}-(?:[\da-f]{4}-){3}[\da-f]{12}\b/i,
];

function checkNotices(repoRoot: string, source: string): string[] {
  const findings: string[] = [];
  const sections = source.split(/^## /m).slice(1);
  for (const name of noticeEntries) {
    if (!sections.some((section) => section.startsWith(name) && /\n.*`[^`\n]+`/.test(section)))
      findings.push(`missing notice for ${name}`);
  }
  if (privateReferences.some((pattern) => pattern.test(source))) findings.push("private reference");
  // The notices reserve inline code for repository files. Upstream paths use links.
  for (const match of source.matchAll(/`([^`\n]+)`/g)) {
    if (match[1] && !repositoryFile(repoRoot, match[1]))
      findings.push(
        `invalid repository path at line ${source.slice(0, match.index).split("\n").length}`,
      );
  }
  return findings;
}

export function checkLicenseFile(repoRoot: string, path: string, source: string): string[] {
  if (path.endsWith("/package.json")) return checkManifest(source);
  if (path === rubric)
    return /cdhash_manifest\.rs.*debt pending/i.test(source.replace(/\s+/g, " "))
      ? ["obsolete manifest signing debt"]
      : [];

  const findings: string[] = [];
  if (source.includes(deferredLicense)) findings.push("premature license stamp");
  if (path === "CLA.md") findings.push(...checkAgreement(source));
  if (path === template && !source.trimEnd().endsWith("\n" + assent) && source.trimEnd() !== assent)
    findings.push("restore exact CLA assent");
  if (path === "CONTRIBUTING.md") {
    for (const target of ["CLA.md", "THIRD_PARTY_NOTICES.md"]) {
      if (!source.includes(`](${target})`)) findings.push(`missing link to ${target}`);
    }
  }
  if (path === "THIRD_PARTY_NOTICES.md") findings.push(...checkNotices(repoRoot, source));
  return findings;
}

export function checkLicenseHygiene(repoRoot: string): string[] {
  const findings: string[] = [];
  for (const path of [...requiredFiles, ...optionalLicenses]) {
    const absolutePath = join(repoRoot, path);
    if (optionalLicenses.includes(path) && !lstatSync(absolutePath, { throwIfNoEntry: false }))
      continue;
    if (!repositoryFile(repoRoot, path)) {
      findings.push(`${path}: missing repository file`);
      continue;
    }
    const source = readFileSync(absolutePath, "utf8").replaceAll("\r\n", "\n");
    for (const message of checkLicenseFile(repoRoot, path, source))
      findings.push(`${path}: ${message}`);
  }
  return findings;
}

if (import.meta.main) {
  const findings = checkLicenseHygiene(resolve(import.meta.dirname, "../.."));
  for (const finding of findings) console.error(finding);
  if (findings.length) process.exitCode = 1;
  else console.log("License hygiene check passed.");
}
