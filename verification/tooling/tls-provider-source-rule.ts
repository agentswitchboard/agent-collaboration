/**
 * The single-owner source rule for `CryptoProvider::install_default` (pq-cryptography/DEL-03
 * N3, F5, F6).
 *
 * The scanned source set comes from Cargo, not a file list: every workspace target's root file
 * (`cargo metadata --no-deps`), followed through `mod name;`, nested inline modules, `mod.rs`,
 * `#[path = "…"]`, every path a `#[cfg_attr(…, path = "…")]` can select (Review DR3) and
 * `include!("…")`. A module file that cannot be found, or a path attribute without a literal
 * string, fails the rule rather than shrinking the set. Production walks skip only items whose `cfg` is test-only
 * (`#[cfg(test)]`, `#[cfg(all(test, …))]`); feature-gated modules are scanned, and code after a
 * test module is still scanned.
 *
 * The rule:
 * - no production file calls `install_default` except the owner module, which must;
 * - the owner's negative control is reachable only from the owner's `integration` test target,
 *   whatever path or name would include it elsewhere;
 * - in test code, only the pinned negative-control fixtures may call `install_default`.
 *
 * Node built-ins only, so a release checkout can run it before `pnpm install`.
 */
import { existsSync, readFileSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { runUngatedProcess, type CommandRunner } from "./ungated-process.ts";
import { nonCodeRust } from "./rust-source-mask.ts";

export const ownerModule = "crates/switchboard-outbound-tls/src/outbound_tls_provider.rs";
export const negativeControl =
  "crates/switchboard-outbound-tls/tests/integration/foreign_provider_preinstalled.rs";
/** Test code allowed to install a foreign provider, each a reviewed negative control. */
export const testInstallers: readonly string[] = [
  negativeControl,
  // F3: the CLI's real entries refuse a provider they did not install.
  "crates/codex-router-cli/tests/integration/tls_provider_startup.rs",
];

const productionKinds = new Set([
  "lib",
  "rlib",
  "dylib",
  "cdylib",
  "staticlib",
  "proc-macro",
  "bin",
  "custom-build",
]);

export type WalkMode = "production" | "test";

/** One `install_default` call site: repository-relative file and 1-based line. */
export interface InstallSite {
  readonly file: string;
  readonly line: number;
}

export interface ModuleWalk {
  readonly files: readonly string[];
  readonly installSites: readonly InstallSite[];
}

function maskNonCode(text: string): string {
  return text.replace(nonCodeRust, (match) => match.replace(/[^\n]/g, " "));
}

function matchingClose(code: string, open: number, openChar: string, closeChar: string): number {
  let depth = 0;
  for (let index = open; index < code.length; index++) {
    if (code[index] === openChar) depth++;
    else if (code[index] === closeChar && --depth === 0) return index;
  }
  throw new Error(`unbalanced ${openChar}${closeChar} at offset ${open}`);
}

/** Whether an attribute's `cfg` predicate can only hold under `--test`. */
export function isTestOnlyAttribute(attribute: string): boolean {
  const compact = attribute.replace(/\s+/g, "");
  const predicate = /^#\[cfg\((.*)\)\]$/.exec(compact)?.[1];
  if (predicate === undefined) return false;
  if (predicate === "test") return true;
  const all = /^all\((.*)\)$/.exec(predicate)?.[1];
  if (all === undefined) return false;
  let depth = 0;
  let start = 0;
  const parts: string[] = [];
  for (let index = 0; index < all.length; index++) {
    const character = all[index];
    if (character === "(") depth++;
    else if (character === ")") depth--;
    else if (character === "," && depth === 0) {
      parts.push(all.slice(start, index));
      start = index + 1;
    }
  }
  parts.push(all.slice(start));
  return parts.includes("test");
}

/** End offset (exclusive) of the item starting at `start` in masked `code`. */
function itemEnd(code: string, start: number): number {
  let depth = 0;
  for (let index = start; index < code.length; index++) {
    const character = code[index];
    if (character === "{" || character === "(" || character === "[") depth++;
    else if (character === ")" || character === "]") depth--;
    else if (character === "}") {
      depth--;
      if (depth === 0) {
        const rest = code.slice(index + 1);
        const next = /^\s*(.)/s.exec(rest);
        if (next?.[1] === ";") return index + 1 + rest.indexOf(";") + 1;
        return index + 1;
      }
    } else if (character === ";" && depth === 0) return index + 1;
  }
  return code.length;
}

interface FileContext {
  readonly path: string;
  /** Directory child modules resolve against before any inline components. */
  readonly ownDirectory: string;
}

function lineOf(text: string, offset: number): number {
  return text.slice(0, offset).split("\n").length;
}

/** The plain (`"…"`) or raw (`r"…"`, `r#"…"#`) string literal at `from`, after an optional `=`. */
function stringLiteralAt(original: string, from: number): string | undefined {
  const rest = original.slice(from);
  const raw = /^\s*(?:=\s*)?r(#*)"/.exec(rest);
  if (raw !== null) {
    const end = rest.indexOf(`"${raw[1] ?? ""}`, raw[0].length);
    return end === -1 ? undefined : rest.slice(raw[0].length, end);
  }
  return /^\s*(?:=\s*)?"((?:\\.|[^"\\])*)"/.exec(rest)?.[1];
}

/** One module file being read: its masked code, position and the state the scan carries. */
interface FileScan {
  readonly context: FileContext;
  readonly mode: WalkMode;
  readonly original: string;
  readonly code: string;
  readonly inline: { name: string; depth: number }[];
  depth: number;
  attributes: { start: number; end: number }[];
  index: number;
}

function startsWord(scan: FileScan): boolean {
  return /\W|^$/.test(scan.code[scan.index - 1] ?? "");
}

function childDirectory(scan: FileScan): string {
  return join(scan.context.ownDirectory, ...scan.inline.map((entry) => entry.name));
}

/** The path literals a module's attributes select: always, or only under some `cfg`. */
interface ModulePaths {
  readonly direct: string[];
  readonly conditional: string[];
}

function unclosable(scan: FileScan, offset: number, what: string): Error {
  return new Error(
    `${scan.context.path}:${lineOf(scan.original, offset)} ${what}; the source set cannot be closed`,
  );
}

/** The top-level comma-separated arguments between `open` and `close`, as offsets. */
function topLevelArguments(code: string, open: number, close: number): [number, number][] {
  const parts: [number, number][] = [];
  let depth = 0;
  let start = open + 1;
  for (let index = open + 1; index < close; index++) {
    const character = code[index] ?? "";
    if ("([{".includes(character)) depth++;
    else if (")]}".includes(character)) depth--;
    else if (character === "," && depth === 0) {
      parts.push([start, index]);
      start = index + 1;
    }
  }
  parts.push([start, close]);
  return parts.filter(([from, to]) => code.slice(from, to).trim() !== "");
}

/**
 * Adds the paths one attribute item can select (Review DR3): `path = "…"`, or every `path`
 * inside a `cfg_attr(predicate, …)`, nested ones included. In a production walk a `cfg_attr`
 * whose predicate is test-only is skipped; any other predicate may hold, so its paths count.
 * A `path` without a literal string fails closed.
 */
function addAttributeItemPaths(
  scan: FileScan,
  start: number,
  end: number,
  underCfg: boolean,
  paths: ModulePaths,
): void {
  const at = start + (/^\s*/.exec(scan.code.slice(start, end))?.[0].length ?? 0);
  const body = scan.code.slice(at, end);
  const path = /^path\b/.exec(body);
  if (path !== null) {
    const literal = stringLiteralAt(scan.original, at + path[0].length);
    if (literal === undefined)
      throw unclosable(scan, at, "#[path] attribute without a literal path");
    (underCfg ? paths.conditional : paths.direct).push(literal);
    return;
  }
  const cfgAttr = /^cfg_attr\s*\(/.exec(body);
  if (cfgAttr === null) return;
  const open = at + cfgAttr[0].length - 1;
  let close: number;
  try {
    close = matchingClose(scan.code, open, "(", ")");
  } catch {
    throw unclosable(scan, at, "unbalanced cfg_attr");
  }
  if (close >= end) throw unclosable(scan, at, "unbalanced cfg_attr");
  const [predicate, ...items] = topLevelArguments(scan.code, open, close);
  if (predicate === undefined) throw unclosable(scan, at, "cfg_attr without a predicate");
  const condition = scan.code.slice(predicate[0], predicate[1]).trim();
  if (scan.mode === "production" && isTestOnlyAttribute(`#[cfg(${condition})]`)) return;
  for (const [from, to] of items) addAttributeItemPaths(scan, from, to, true, paths);
}

/** Every path literal the pending attributes on a module can select. */
function modulePaths(scan: FileScan): ModulePaths {
  const paths: ModulePaths = { direct: [], conditional: [] };
  for (const attribute of scan.attributes)
    addAttributeItemPaths(scan, attribute.start + 2, attribute.end - 1, false, paths);
  return paths;
}

/**
 * Every file a `mod name;` declaration can load, each with the directory its own children use:
 * a direct `#[path]`, every `cfg_attr` path, and, without a direct path, the default
 * `name.rs` / `name/mod.rs` too (the default alone when no `cfg_attr` path is given).
 */
function declaredModules(scan: FileScan, name: string): FileContext[] {
  const { direct, conditional } = modulePaths(scan);
  // A path-loaded module resolves its own children beside itself, like `mod.rs`.
  const base = scan.inline.length === 0 ? dirname(scan.context.path) : childDirectory(scan);
  const selected = [...direct, ...conditional].map((literal): FileContext => {
    const path = resolve(base, literal);
    return { path, ownDirectory: dirname(path) };
  });
  if (direct.length > 0) return selected;
  const flat = join(childDirectory(scan), `${name}.rs`);
  const nested = join(childDirectory(scan), name, "mod.rs");
  if (existsSync(flat))
    return [...selected, { path: flat, ownDirectory: join(dirname(flat), name) }];
  if (existsSync(nested) || selected.length === 0)
    return [...selected, { path: nested, ownDirectory: dirname(nested) }];
  return selected;
}

/** Handles a structural character or attribute at the scan position; false when there is none. */
function scanStructure(scan: FileScan): boolean {
  const { code } = scan;
  const character = code[scan.index] ?? "";
  if (/\s/.test(character)) scan.index++;
  else if (code.startsWith("#![", scan.index))
    scan.index = matchingClose(code, scan.index + 2, "[", "]") + 1;
  else if (code.startsWith("#[", scan.index)) {
    const end = matchingClose(code, scan.index + 1, "[", "]") + 1;
    scan.attributes.push({ start: scan.index, end });
    scan.index = end;
  } else if (
    scan.mode === "production" &&
    scan.attributes.some((attribute) =>
      isTestOnlyAttribute(code.slice(attribute.start, attribute.end)),
    )
  ) {
    scan.index = itemEnd(code, scan.index);
    scan.attributes = [];
  } else if (character === "{" || character === "}" || character === ";") {
    if (character === "{") scan.depth++;
    if (character === "}") {
      scan.depth--;
      if (scan.inline.at(-1)?.depth === scan.depth) scan.inline.pop();
    }
    scan.attributes = [];
    scan.index++;
  } else return false;
  return true;
}

/** Handles `mod` and `include!` at the scan position; false when there is neither. */
function scanModuleItem(scan: FileScan, pending: FileContext[]): boolean {
  const rest = scan.code.slice(scan.index);
  const moduleMatch = /^mod\s+(?:r#)?([A-Za-z_][A-Za-z0-9_]*)\s*([;{])/.exec(rest);
  if (moduleMatch?.[1] !== undefined && startsWord(scan)) {
    if (moduleMatch[2] === "{") {
      // A direct `#[path]` names the inline module's directory; a conditional one cannot be
      // followed for both outcomes, so it fails closed.
      const { direct, conditional } = modulePaths(scan);
      if (conditional.length > 0 || direct.length > 1)
        throw unclosable(
          scan,
          scan.index,
          `conditional #[path] on inline module ${moduleMatch[1]}`,
        );
      scan.inline.push({ name: direct[0] ?? moduleMatch[1], depth: scan.depth });
      scan.depth++;
    } else pending.push(...declaredModules(scan, moduleMatch[1]));
    scan.attributes = [];
    scan.index += moduleMatch[0].length;
    return true;
  }
  const include = /^include!\s*\(/.exec(rest);
  if (include === null || !startsWord(scan)) return false;
  const open = scan.index + include[0].length - 1;
  const literal = stringLiteralAt(scan.original, open + 1);
  if (literal === undefined)
    throw new Error(
      `${scan.context.path}:${lineOf(scan.original, scan.index)} include! without a literal path`,
    );
  pending.push({
    path: resolve(dirname(scan.context.path), literal),
    ownDirectory: scan.context.ownDirectory,
  });
  scan.index = matchingClose(scan.code, open, "(", ")") + 1;
  return true;
}

function scanFile(
  context: FileContext,
  mode: WalkMode,
  pending: FileContext[],
  installSites: InstallSite[],
): void {
  const original = readFileSync(context.path, "utf8");
  const scan: FileScan = {
    context,
    mode,
    original,
    code: maskNonCode(original),
    inline: [],
    depth: 0,
    attributes: [],
    index: 0,
  };
  while (scan.index < scan.code.length) {
    if (scanStructure(scan) || scanModuleItem(scan, pending)) continue;
    const word = /^[A-Za-z_][A-Za-z0-9_]*/.exec(scan.code.slice(scan.index))?.[0];
    if (word === undefined) {
      scan.index++;
      continue;
    }
    if (word === "install_default" && startsWord(scan))
      installSites.push({ file: context.path, line: lineOf(original, scan.index) });
    scan.index += word.length;
  }
}

/**
 * Every file the module tree rooted at `rootFile` compiles in `mode`, and every
 * `install_default` call among them. Paths are absolute.
 */
export function walkModuleTree(rootFile: string, mode: WalkMode): ModuleWalk {
  const files: string[] = [];
  const installSites: InstallSite[] = [];
  const visited = new Set<string>();
  const pending: FileContext[] = [
    { path: resolve(rootFile), ownDirectory: dirname(resolve(rootFile)) },
  ];
  while (pending.length > 0) {
    const context = pending.pop();
    if (context === undefined || visited.has(context.path)) continue;
    visited.add(context.path);
    if (!existsSync(context.path))
      throw new Error(
        `module file ${context.path} does not exist; the source set cannot be closed`,
      );
    files.push(context.path);
    scanFile(context, mode, pending, installSites);
  }
  return { files, installSites };
}

/** A workspace target's root, as `cargo metadata --no-deps` lists it. */
export interface WorkspaceTarget {
  readonly packageName: string;
  readonly targetName: string;
  readonly kinds: readonly string[];
  readonly rootFile: string;
}

export function workspaceTargets(
  repositoryRoot: string,
  runner: CommandRunner = runUngatedProcess,
): WorkspaceTarget[] {
  const result = runner(["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"], {
    cwd: repositoryRoot,
  });
  if (result.status !== 0)
    throw new Error(`cargo metadata exited ${result.status}: ${result.stderr}`);
  const metadata = JSON.parse(result.stdout) as {
    packages: { name: string; targets: { name: string; kind: string[]; src_path: string }[] }[];
  };
  return metadata.packages.flatMap((pkg) =>
    pkg.targets.map((target) => ({
      packageName: pkg.name,
      targetName: target.name,
      kinds: target.kind,
      rootFile: target.src_path,
    })),
  );
}

function isProductionTarget(target: WorkspaceTarget): boolean {
  return target.kinds.some((kind) => productionKinds.has(kind));
}

/** Install sites (repository-relative) that break the rule in one walk of one target. */
function installSiteViolations(
  label: string,
  mode: WalkMode,
  sites: readonly InstallSite[],
): string[] {
  return sites
    .filter((site) => site.file !== ownerModule)
    .filter((site) => mode === "production" || !testInstallers.includes(site.file))
    .map((site) =>
      mode === "production"
        ? `${label}: production install_default at ${site.file}:${site.line}`
        : `${label}: test install_default at ${site.file}:${site.line} is not a pinned negative control`,
    );
}

/** Every violation of the rule over `targets`; empty when it holds. */
export function installDefaultRuleViolations(
  repositoryRoot: string,
  targets: readonly WorkspaceTarget[],
): string[] {
  const root = resolve(repositoryRoot);
  const relativeTo = (path: string) => relative(root, path);
  const violations: string[] = [];
  let ownerInstalls = false;
  const negativeControlReachers: string[] = [];
  for (const target of targets) {
    const label = `${target.packageName} ${target.kinds.join("/")} target ${target.targetName}`;
    const production = isProductionTarget(target);
    const walks: [WalkMode, ModuleWalk][] = production
      ? [
          ["production", walkModuleTree(target.rootFile, "production")],
          ["test", walkModuleTree(target.rootFile, "test")],
        ]
      : [["test", walkModuleTree(target.rootFile, "test")]];
    for (const [mode, walk] of walks) {
      if (walk.files.map(relativeTo).includes(negativeControl)) {
        if (mode === "production")
          violations.push(`${label} compiles the negative control ${negativeControl}`);
        else negativeControlReachers.push(`${target.packageName}::${target.targetName}`);
      }
      const sites = walk.installSites.map((site) => ({ ...site, file: relativeTo(site.file) }));
      if (mode === "production" && sites.some((site) => site.file === ownerModule))
        ownerInstalls = true;
      violations.push(...installSiteViolations(label, mode, sites));
    }
  }
  if (!ownerInstalls)
    violations.push(`the owner ${ownerModule} no longer installs the provider in production`);
  const reachers = [...new Set(negativeControlReachers)];
  if (reachers.length !== 1 || reachers[0] !== "switchboard-outbound-tls::integration")
    violations.push(
      `the negative control must be reachable only from switchboard-outbound-tls::integration, found: ${reachers.join(", ") || "none"}`,
    );
  return violations;
}

/** Runs the rule over the workspace at `repositoryRoot`; returns a summary or throws. */
export function checkInstallDefaultSourceRule(
  repositoryRoot: string,
  runner: CommandRunner = runUngatedProcess,
): string {
  const targets = workspaceTargets(repositoryRoot, runner);
  const violations = installDefaultRuleViolations(repositoryRoot, targets);
  if (violations.length > 0)
    throw new Error(`install_default single-owner rule failed:\n  ${violations.join("\n  ")}`);
  return `install_default single-owner rule holds across ${targets.length} workspace targets`;
}
