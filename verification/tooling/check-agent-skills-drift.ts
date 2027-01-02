import { execFileSync } from "node:child_process";
import { lstatSync, readFileSync } from "node:fs";
import { join } from "node:path";
import cliSubcommands from "./cli-subcommands.json" with { type: "json" };

const publishedGuidance = ["agent-skills/", "docs/agent-guidance/"];
const guidanceDirectories = [...publishedGuidance, ".agents/skills/"];
const scanDirectories = ["crates/", ...guidanceDirectories];
const crateSourcePath = /^crates\/[^/]+\/src\//;
const refusalSourcePath =
  /^crates\/(?:central-person-link-client|codex-router-cli|collaboration-service|switchboard-coordination-ports)\/src\//;

const forbiddenGuidance = [
  [/\bapp\.getagentswitchboard\.com\b/, "use the machine's enrolled Sign-in origin"],
  [
    /\bnever\s+run\s+`?codex-router\s+session\s+admit\b/i,
    "tell directly opened chats to request admission",
  ],
  [
    /\bcodex-router\s+session\s+admit\s+--workspace\s+<workspace-id>\s+--session\s+<session-id>/,
    "use the default-workspace admission instructions",
  ],
  [/\breferences\/message-board\.md\b/, "remove the deleted message-board reference"],
] as const;

interface DriftFinding {
  readonly line: number;
  readonly message: string;
}

interface CommandExample {
  readonly text: string;
  readonly line: number;
  readonly shellBlock: boolean;
}

function* inlineCode(text: string, firstLine: number): Iterable<CommandExample> {
  for (const match of text.matchAll(/(?<![\\`])(`+)(?!`)([\s\S]*?)(?<!`)\1(?!`)/g)) {
    const code = match[2];
    if (code === undefined) continue;
    const command = code.trimStart();
    const leadingSpace = code.slice(0, code.length - command.length);
    yield {
      text: command,
      line: firstLine + (text.slice(0, match.index) + leadingSpace).split("\n").length - 1,
      shellBlock: false,
    };
  }
}

function* markdownCommandExamples(source: string): Iterable<CommandExample> {
  let fence: { delimiter: string; shell: boolean } | undefined;
  let section: string[] = [];
  let firstLine = 1;
  for (const [index, line] of source.split(/\r?\n/).entries()) {
    if (fence === undefined) {
      const opener = /^\s*(`{3,}|~{3,})\s*([^\s`~]*)/.exec(line);
      const delimiter = opener?.[1];
      if (opener !== null && delimiter !== undefined) {
        yield* inlineCode(section.join("\n"), firstLine);
        fence = { delimiter, shell: opener[2] === "sh" || opener[2] === "bash" };
        section = [];
        firstLine = index + 2;
        continue;
      }
    } else {
      const trimmed = line.trim();
      const { delimiter, shell } = fence;
      if (
        trimmed.startsWith(delimiter) &&
        [...trimmed].every((character) => character === delimiter[0])
      ) {
        if (shell) yield { text: section.join("\n"), line: firstLine, shellBlock: true };
        fence = undefined;
        section = [];
        firstLine = index + 2;
        continue;
      }
    }
    section.push(line);
  }
  if (fence === undefined) yield* inlineCode(section.join("\n"), firstLine);
  else if (fence.shell) yield { text: section.join("\n"), line: firstLine, shellBlock: true };
}

type DocumentedCli = keyof typeof cliSubcommands;

function isDocumentedCli(word: string): word is DocumentedCli {
  return Object.hasOwn(cliSubcommands, word);
}

function* checkCommandExample(example: CommandExample): Iterable<DriftFinding> {
  // Quoted strings stay opaque and comments consume their line. Operators, newlines
  // and substitutions can start a new command. A continuation keeps its command.
  const shellTokens =
    /#[^\n]*|\\\n|\n|&&|\|\||[;|&()]|(?:[^\s;|&()"'\\]+|"(?:[^"\\]|\\[\s\S])*"|'[^']*'|\\[^\n])+/g;
  let atCommandStart = true;
  let invoked: { cli: DocumentedCli; line: number } | undefined;
  let line = example.line;
  for (const [token] of example.text.matchAll(shellTokens)) {
    const tokenLine = line;
    line += token.split("\n").length - 1;
    if (token === "\\\n" || token.startsWith("#") || (token === "\n" && !example.shellBlock)) {
      continue;
    }
    if (/^(?:\n|&&|\|\||[;|&()])$/.test(token)) {
      atCommandStart = true;
      invoked = undefined;
    } else if (invoked !== undefined) {
      if (
        /^[A-Za-z0-9_][A-Za-z0-9_.-]*$/.test(token) &&
        !cliSubcommands[invoked.cli].includes(token)
      ) {
        yield {
          line: invoked.line,
          message: `unknown top-level CLI subcommand \`${invoked.cli} ${token}\``,
        };
      }
      invoked = undefined;
    } else if (atCommandStart) {
      if (/^[A-Za-z_][A-Za-z0-9_]*=/.test(token) || token === "$") continue;
      if (isDocumentedCli(token)) invoked = { cli: token, line: tokenLine };
      atCommandStart = false;
    }
  }
}

function recommendsCentralWorkspaces(line: string): boolean {
  const centralWorkspaces = /\bcodex-router\s+central\s+workspaces\b/g;
  const explicitProhibition = /\b(?:never|do not|don't)\s+(?:run|use)\s+[`"']?$/i;
  return [...line.matchAll(centralWorkspaces)].some(
    (match) => !explicitProhibition.test(line.slice(0, match.index)),
  );
}

export function findAgentSkillsDrift(path: string, source: string): DriftFinding[] {
  if (!scanDirectories.some((directory) => path.startsWith(directory))) return [];
  const guidance = guidanceDirectories.some((directory) => path.startsWith(directory));
  const checkRetiredBoard =
    guidance ||
    (crateSourcePath.test(path) &&
      path !== "crates/agent-collaboration/src/board/board_commands.rs");
  const checkWorkspaceAdvice =
    guidance ||
    (refusalSourcePath.test(path) && path !== "crates/codex-router-cli/src/cli_context.rs");
  const findings: DriftFinding[] = [];
  for (const [index, line] of source.split(/\r?\n/).entries()) {
    for (const [pattern, message] of forbiddenGuidance) {
      if (pattern.test(line)) findings.push({ line: index + 1, message });
    }
    if (checkRetiredBoard && /\bagent-collaboration\s+board(?!\s+search\b)(?![\w-])/.test(line)) {
      findings.push({ line: index + 1, message: "use a current Central board command group" });
    }
    if (guidance && /\bv0\.1\.181\b/.test(line)) {
      findings.push({ line: index + 1, message: "remove the stale v0.1.181 version pin" });
    }
    if (checkWorkspaceAdvice && recommendsCentralWorkspaces(line)) {
      findings.push({
        line: index + 1,
        message: "use `codex-router session default-workspace show --json` for chat admission",
      });
    }
  }
  if (path.endsWith(".md") && publishedGuidance.some((directory) => path.startsWith(directory))) {
    for (const example of markdownCommandExamples(source))
      findings.push(...checkCommandExample(example));
  }
  return findings.sort((left, right) => left.line - right.line);
}

function main(): number {
  try {
    const repositoryRoot = execFileSync("git", ["rev-parse", "--show-toplevel"], {
      encoding: "utf8",
    }).trimEnd();
    const listing = execFileSync(
      "git",
      [
        "ls-files",
        "--cached",
        "--others",
        "--exclude-standard",
        "-z",
        "--",
        ...scanDirectories,
        ":(exclude,glob)**/target/**",
      ],
      { cwd: repositoryRoot, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 },
    );
    let scanned = 0;
    let violations = 0;
    for (const path of [...new Set(listing.split("\0").filter(Boolean))].sort()) {
      const absolutePath = join(repositoryRoot, path);
      if (!lstatSync(absolutePath, { throwIfNoEntry: false })?.isFile()) continue;
      scanned++;
      for (const finding of findAgentSkillsDrift(path, readFileSync(absolutePath, "utf8"))) {
        console.error(`${path}:${finding.line}: ${finding.message}`);
        violations++;
      }
    }
    if (violations > 0) return 1;
    console.log(`Agent skills drift check passed: ${scanned} files scanned.`);
    return 0;
  } catch (error) {
    console.error(
      `Agent skills drift check failed: ${error instanceof Error ? error.message : String(error)}`,
    );
    return 2;
  }
}

if (import.meta.main) process.exitCode = main();
