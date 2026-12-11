// The Router's PreToolUse hook for a Claude session it started in auto
// (D1 R18). Claude runs it before a Write, Edit, MultiEdit, NotebookEdit or
// Bash call, with the call as JSON on stdin. A call that names a path
// outside the session's work roots is answered "ask", so Claude asks the
// Router (and the session's approver) instead of letting its own classifier
// decide; anything else gets no answer, and Claude's own auto mode and the
// owner's settings decide as usual.
//
// argv[2] is a JSON array of the Router's work roots for the session. A path
// is inside when, resolved through symlinks, it lies under one of them or
// under an additionalDirectories entry of the owner's or the project's own
// Claude settings (the Router adds to those grants, never replaces them).
// argv[3], when given, is a JSON array of folders a Bash command that can't
// write may also read (the agents' installed skill folders); a write there
// still asks. Input this hook can't read for certain is answered "ask".
//
// A Bash command is read the way a shell reads it: each character keeps how
// it was quoted, redirections are operators, a `{a,b}` list in a command's
// words is expanded, a `cd` moves the folder later relative paths are
// judged in, and grep, rg, sed and awk are read by their own arguments (a
// search pattern is data; a sed or awk script is scanned for the files it
// touches).

import { existsSync, lstatSync, readFileSync, realpathSync } from "node:fs";
import { homedir } from "node:os";
import { basename, dirname, isAbsolute, join, resolve } from "node:path";

type HookAnswer = { readonly ask: false } | { readonly ask: true; readonly reason: string };

const DEVICE_PATHS = ["/dev/null", "/dev/stdin", "/dev/stdout", "/dev/stderr", "/dev/tty"];
/// Programs that only read and print, run from any folder without asking
/// when nothing is redirected (D1 R18: a write or a shell command outside
/// asks; these write nothing).
/// `uniq` is absent: its second operand is a file it writes. `find`, `sort`,
/// `sed` and `awk` are absent: each can write or run a program. `diff` is
/// absent: comparing two folders reads their children by name and follows a
/// child link out, past every path this hook can see.
const READ_ONLY_PROGRAMS = new Set([
  "ls", "cat", "head", "tail", "wc", "grep", "egrep", "fgrep", "rg", "stat", "file", "pwd", "echo",
  "printf", "which", "true", "false", "test", "du", "cd", "basename", "dirname", "realpath",
  "readlink", "tr", "cut", "cmp", "comm",
]);
/// The most words one brace expansion may make before the hook asks.
const MAX_BRACE_EXPANSION_WORDS = 64;
/// Shell operators, longest first so `&>>` wins over `&>` and `&`.
const SHELL_OPERATORS = [
  "&>>", "<<<", "<<-", "&&", "||", "|&", ";;", "&>", ">>", ">|", ">&", "<&", "<>", "<<",
  ";", "|", "&", "(", ")", "<", ">",
];
const REDIRECTION_OPERATORS = new Set(["&>>", "<<<", "<<-", "&>", ">>", ">|", ">&", "<&", "<>", "<<", "<", ">"]);
/// Redirections that open their target for writing.
const WRITING_REDIRECTIONS = new Set([">", ">>", ">|", "&>", "&>>", "<>", ">&"]);

/// How one character of a word was written: the shell expands only bare and
/// double-quoted characters.
type Quoting = "bare" | "double" | "single" | "escaped";
/// One character of a word; `segment` numbers the quoted or unquoted run it
/// was written in, so a variable name never runs on across a quote.
type WordCharacter = { readonly character: string; readonly quoting: Quoting; readonly segment: number };
type ShellWord = readonly WordCharacter[];
/// One argument a program receives: its word after the shell's expansions,
/// and whether a `~` right after its first `=` was written unquoted (only
/// then may a --flag=~/value be taken as a path under home).
type Argument = { readonly text: string; readonly bareTildeAfterEquals: boolean };
/// One shell token: a word, a command separator, or a redirection operator
/// (the file-descriptor number written before it dropped). A word is
/// `quoted` when any quote or backslash was written in it, even one that
/// left no character (`""`, `''`).
type ShellToken =
  | { readonly kind: "word"; readonly word: ShellWord; readonly quoted: boolean }
  | { readonly kind: "separator"; readonly operator: string }
  | { readonly kind: "redirection"; readonly operator: string };
type Redirection = { readonly operator: string; readonly target: ShellWord };
/// A word of a command, and whether any quoting was written in it: a word
/// that expands to nothing is dropped only when it had none.
type CommandWord = { readonly characters: ShellWord; readonly quoted: boolean };
/// One simple command: the NAME=value assignments before its command word,
/// its words, its redirections, and the separator written after it (`&&`,
/// `;`, a newline, `|` ...), if any.
type SimpleCommand = {
  readonly assignments: readonly ShellWord[];
  readonly words: readonly CommandWord[];
  readonly redirections: readonly Redirection[];
  readonly followedBy: string | undefined;
};
/// A heredoc whose body starts on the next line.
type Heredoc = { readonly delimiter: string; readonly expands: boolean; readonly stripTabs: boolean };

/// What a program does with one of its words. `sed-script-if-bsd` is the
/// script BSD sed runs when it took the word before as `-i`'s backup suffix.
type WordRole = "path" | "data" | "sed-script" | "sed-script-if-bsd" | "awk-program";
type JudgedWord = { readonly role: WordRole; readonly argument: Argument };
/// What an option's value is to its program.
type OptionValue =
  | "path" | "data" | "pattern" | "pattern-file" | "script" | "script-file" | "program" | "program-file" | "suffix";
const OPTION_VALUE_ROLES: Readonly<Record<OptionValue, WordRole>> = {
  path: "path", "pattern-file": "path", "script-file": "path", "program-file": "path",
  data: "data", pattern: "data", suffix: "data", script: "sed-script", program: "awk-program",
};
type OptionGrammar = {
  /// Short options that take a value, attached or as the next word.
  readonly short: ReadonlyMap<string, OptionValue>;
  /// Long options that take a value, written `=value` or as the next word.
  readonly long: ReadonlyMap<string, OptionValue>;
  /// Long options whose optional value is only ever written `=value`.
  readonly longAttached: ReadonlyMap<string, OptionValue>;
};
type ParsedArguments = {
  readonly values: ReadonlyArray<{ readonly kind: OptionValue; readonly argument: Argument }>;
  readonly operands: readonly Argument[];
  readonly flags: ReadonlySet<string>;
  /// The argument after a bare `-i`/`-I` not taken as a backup suffix (BSD sed takes it).
  readonly unclaimedSuffix: Argument | undefined;
};

function optionGrammar(
  short: Record<string, OptionValue>,
  long: Record<string, OptionValue>,
  longAttached: Record<string, OptionValue> = {},
): OptionGrammar {
  return {
    short: new Map(Object.entries(short)),
    long: new Map(Object.entries(long)),
    longAttached: new Map(Object.entries(longAttached)),
  };
}

// Option lists checked against this Mac's `man grep` (BSD grep), `rg -h`
// (ripgrep 15.2.0), `man sed` and `man awk`, with GNU grep, sed and gawk's
// value-taking options added. An optional value is taken only when attached.
const GREP_OPTIONS = optionGrammar(
  { A: "data", B: "data", C: "data", m: "data", d: "data", D: "data", e: "pattern", f: "pattern-file" },
  {
    "after-context": "data", "before-context": "data", "max-count": "data", directories: "data",
    devices: "data", label: "data", include: "data", exclude: "data", "exclude-dir": "data",
    "include-dir": "data", "group-separator": "data", regexp: "pattern", file: "pattern-file",
    "exclude-from": "path",
  },
  { color: "data", colour: "data", context: "data", "binary-files": "data" },
);
const RG_OPTIONS = optionGrammar(
  {
    e: "pattern", f: "pattern-file", A: "data", B: "data", C: "data", m: "data", g: "data", t: "data",
    T: "data", M: "data", j: "data", E: "data", d: "data", r: "data",
  },
  Object.fromEntries([
    ["regexp", "pattern"], ["file", "pattern-file"], ["pre", "path"], ["ignore-file", "path"], ["hostname-bin", "path"],
    ...[
      "pre-glob", "dfa-size-limit", "encoding", "engine", "max-count", "regex-size-limit", "threads", "glob",
      "iglob", "max-depth", "max-filesize", "type", "type-not", "type-add", "type-clear", "after-context",
      "before-context", "color", "colors", "context", "context-separator", "field-context-separator",
      "field-match-separator", "hyperlink-format", "max-columns", "path-separator", "replace", "sort", "sortr",
      "generate",
    ].map((name) => [name, "data"]),
  ]),
);
const SED_OPTIONS = optionGrammar(
  { e: "script", f: "script-file", i: "suffix", I: "suffix" },
  { expression: "script", file: "script-file" },
  { "in-place": "suffix", "line-length": "data" },
);
const AWK_OPTIONS = optionGrammar(
  { f: "program-file", v: "data", F: "data", e: "program", i: "path", l: "path", E: "program-file", W: "data" },
  {
    file: "program-file", assign: "data", "field-separator": "data", source: "program", include: "path",
    load: "path", exec: "program-file",
  },
);
/// awk keywords after which a `/` starts a regular expression, not a division.
const AWK_REGEX_KEYWORDS = new Set(["print", "printf", "return", "case", "do", "else", "in"]);

/// Thrown for input the hook can't read for certain; answered ask.
class UnreadableCommand extends Error {}

function unreadable(what: string): never {
  throw new UnreadableCommand(what);
}

function main(): void {
  let answer: HookAnswer;
  try {
    answer = decide(process.argv[2], process.argv[3], readFileSync(0, "utf8"));
  } catch (error) {
    answer = { ask: true, reason: `the Router's work-roots hook could not read the call: ${String(error)}` };
  }
  if (answer.ask) {
    process.stdout.write(
      JSON.stringify({
        hookSpecificOutput: {
          hookEventName: "PreToolUse",
          permissionDecision: "ask",
          permissionDecisionReason: answer.reason,
        },
      }),
    );
  }
}

function decide(rootsArgument: string | undefined, readOnlyArgument: string | undefined, stdin: string): HookAnswer {
  const routerRoots: unknown = JSON.parse(rootsArgument ?? "");
  if (!isStringArray(routerRoots))
    return { ask: true, reason: "the Router's work-roots hook was started without its roots" };
  const readOnlyGiven: unknown = readOnlyArgument === undefined ? [] : JSON.parse(readOnlyArgument);
  if (!isStringArray(readOnlyGiven))
    return { ask: true, reason: "the Router's work-roots hook was started with unreadable read-only roots" };
  const call: unknown = JSON.parse(stdin);
  if (!isRecord(call)) return { ask: true, reason: "the tool call is not a JSON object" };
  const cwd = typeof call.cwd === "string" && isAbsolute(call.cwd) ? call.cwd : undefined;
  if (cwd === undefined) return { ask: true, reason: "the tool call names no absolute working folder" };
  const roots = [...routerRoots, ...ownedAdditionalDirectories(cwd)]
    .map(canonical)
    .filter((root): root is string => root !== undefined);
  const input = isRecord(call.tool_input) ? call.tool_input : {};
  const tool = String(call.tool_name ?? "");
  let named: { readonly paths: readonly string[]; readonly couldWrite: boolean };
  try {
    named = namedPaths(tool, input, cwd);
  } catch (error) {
    if (!(error instanceof UnreadableCommand)) throw error;
    return { ask: true, reason: `the command can't be read for certain: ${error.message}` };
  }
  const resolvedCwd = canonical(cwd);
  const cwdInside = resolvedCwd !== undefined && roots.some((root) => under(resolvedCwd, root));
  if (tool === "Bash" && !cwdInside && named.couldWrite)
    return { ask: true, reason: `the command runs in ${cwd}, outside the Router's work roots for this session` };
  // Only a command that can't write may also read the read-only roots.
  const readOnlyRoots = readOnlyGiven.map(canonical).filter((root): root is string => root !== undefined);
  const readable = named.couldWrite ? roots : [...roots, ...readOnlyRoots];
  for (const path of named.paths) {
    if (DEVICE_PATHS.includes(path)) continue;
    const resolved = canonical(path);
    if (resolved !== undefined && readable.some((root) => under(resolved, root))) continue;
    if (resolved !== undefined && readOnlyRoots.some((root) => under(resolved, root)))
      return { ask: true, reason: `${path} is in an agent skill folder, which this session may read but not write` };
    return { ask: true, reason: `${path} is outside the Router's work roots for this session` };
  }
  return { ask: false };
}

function isStringArray(value: unknown): value is string[] {
  return Array.isArray(value) && value.every((entry) => typeof entry === "string");
}

/// The paths a call names, resolved against the working folder, and whether
/// a Bash command could write. Throws when the call can't be read for certain.
function namedPaths(
  tool: string,
  input: Record<string, unknown>,
  cwd: string,
): { readonly paths: readonly string[]; readonly couldWrite: boolean } {
  switch (tool) {
    case "Write":
    case "Edit":
    case "MultiEdit":
      if (typeof input.file_path !== "string") unreadable("the call names no file");
      return { paths: [resolve(cwd, input.file_path)], couldWrite: true };
    case "NotebookEdit":
      if (typeof input.notebook_path !== "string") unreadable("the call names no notebook");
      return { paths: [resolve(cwd, input.notebook_path)], couldWrite: true };
    case "Bash": {
      if (typeof input.command !== "string") unreadable("the call names no command");
      const commands = simpleCommands(shellTokens(input.command));
      return { paths: bashCommandPaths(commands, cwd), couldWrite: commandCouldWrite(commands) };
    }
    default:
      return { paths: [], couldWrite: false };
  }
}

/// Every path a command line names, resolved in each folder its simple
/// command may run in. A `cd` moves the commands joined to it by `&&` into
/// its target; after any other separator the command may run in any folder
/// reached so far (the `cd` may have failed, run in a subshell or a
/// pipeline), so each relative path is judged in all of them.
function bashCommandPaths(commands: readonly SimpleCommand[], cwd: string): string[] {
  const paths: string[] = [];
  let reached = [cwd];
  let current = [cwd];
  for (const command of commands) {
    const args = commandArguments(command);
    const named = commandPaths(command, args);
    for (const folder of current) paths.push(...named.map((path) => resolve(folder, path)));
    const target = changedFolder(args);
    if (target !== undefined) {
      const targets = current.map((folder) => resolve(folder, target));
      reached = [...new Set([...reached, ...targets])];
      current = command.followedBy === "&&" ? targets : reached;
    } else if (command.followedBy !== "&&") current = reached;
  }
  return paths;
}

/// The folder a `cd` (or `pushd`) moves to, unresolved; undefined for any
/// other command. Throws when the target can't be named for certain: `cd -`,
/// `popd`, an option, more than one operand, or a relative target that
/// `CDPATH` could redirect.
function changedFolder(args: readonly Argument[]): string | undefined {
  const words = args.map(({ text }) => text);
  const start = words[0] === "builtin" || words[0] === "command" ? 1 : 0;
  const [program, ...operands] = words.slice(start);
  if (program === "popd") unreadable("popd");
  if (program !== "cd" && program !== "pushd") return undefined;
  if (operands.includes("-")) unreadable("cd -");
  if (operands.some((operand) => operand.startsWith("-"))) unreadable("a cd option");
  if (operands.length > 1) unreadable("a cd with more than one operand");
  const [target] = operands;
  if (target === undefined) return homedir();
  if (!isAbsolute(target) && !/^\.\.?(\/|$)/.test(target) && (process.env.CDPATH ?? "") !== "")
    unreadable("a cd that CDPATH could redirect");
  return target;
}

/// A command's words as the program receives them: `{a,b}` lists expanded,
/// then every word expanded with its quoting. A wholly unquoted word that
/// expands to nothing is dropped by the shell, shifting the arguments after
/// it, so it can't be read.
function commandArguments(command: SimpleCommand): Argument[] {
  return command.words.flatMap(expandBraces).map(({ characters, quoted }): Argument => {
    const text = expandWord(characters, true);
    if (text === "" && !quoted) unreadable("an unquoted expansion that leaves no word");
    const equals = characters.findIndex(({ character }) => character === "=");
    const afterEquals = equals < 0 ? undefined : characters[equals + 1];
    return { text, bareTildeAfterEquals: afterEquals?.character === "~" && afterEquals.quoting === "bare" };
  });
}

/// A word with each bare `{alt,alt,...}` list expanded into its words, left
/// to right, as the shell does before any other expansion. A bare `{...}`
/// without a bare comma (`{}`, `{x}`) is literal. Throws for a list it won't
/// expand: nested, a `..` sequence, unclosed, or more than
/// MAX_BRACE_EXPANSION_WORDS words.
function expandBraces(word: CommandWord): CommandWord[] {
  const characters = word.characters;
  const bare = (at: number, character: string): boolean =>
    characters[at]?.quoting === "bare" && characters[at].character === character;
  let expanded: WordCharacter[][] = [[]];
  let index = 0;
  while (index < characters.length) {
    let end = index + 1;
    let alternatives: WordCharacter[][] = [[characters[index]]];
    if (bare(index, "$") && bare(index + 1, "{")) {
      // A ${NAME} is a variable, copied through its closing brace.
      const close = characters.findIndex((_, at) => at > index && bare(at, "}"));
      end = close < 0 ? characters.length : close + 1;
      alternatives = [characters.slice(index, end)];
    } else if (bare(index, "{")) {
      const list = braceList(characters, index, bare);
      if (list !== undefined) ({ alternatives, end } = list);
    }
    expanded = expanded.flatMap((before) => alternatives.map((alternative) => [...before, ...alternative]));
    if (expanded.length > MAX_BRACE_EXPANSION_WORDS)
      unreadable(`a brace expansion of more than ${MAX_BRACE_EXPANSION_WORDS} words`);
    index = end;
  }
  return expanded.map((characters) => ({ characters, quoted: word.quoted }));
}

/// The alternatives of the bare `{` list opened at `open` and the index past
/// its `}`; undefined when it holds no bare comma, so it stays literal. A
/// `..` in a comma list is path text; in a list without one it may be a
/// sequence (`{1..5}`), which can't be read.
function braceList(
  characters: ShellWord,
  open: number,
  bare: (at: number, character: string) => boolean,
): { alternatives: WordCharacter[][]; end: number } | undefined {
  const alternatives: WordCharacter[][] = [[]];
  let sequenceLike = false;
  for (let at = open + 1; at < characters.length; at += 1) {
    if (bare(at, "{")) unreadable("a nested brace expansion");
    sequenceLike ||= bare(at, ".") && bare(at + 1, ".");
    if (bare(at, "}")) {
      if (alternatives.length > 1) return { alternatives, end: at + 1 };
      if (sequenceLike) unreadable("a brace sequence expansion");
      return undefined;
    }
    if (bare(at, ",")) alternatives.push([]);
    else alternatives[alternatives.length - 1].push(characters[at]);
  }
  if (alternatives.length > 1) unreadable("an unclosed brace expansion");
  return undefined;
}

/// Every path a simple command names, unresolved: each file a redirection
/// opens, the command word when it is a path, and the arguments its program
/// takes as paths (or the files its sed or awk script touches).
function commandPaths(command: SimpleCommand, words: readonly Argument[]): string[] {
  const paths: string[] = [];
  for (const redirection of command.redirections) {
    const file = redirectionTarget(redirection);
    if (file !== undefined) paths.push(file);
  }
  // An assignment's value is expanded too (without field splitting), so it
  // must be readable.
  for (const assignment of command.assignments)
    expandWord(assignment.slice(literal(assignment).indexOf("=") + 1), false);
  // Each argument is judged as the program receives it, options included.
  const [program, ...args] = words;
  if (program === undefined) return paths;
  const addPath = (argument: Argument): void => {
    const candidate = pathCandidate(argument);
    if (candidate !== undefined) paths.push(candidate);
  };
  // A command named by a path is still a path it runs.
  if (program.text.includes("/")) addPath(program);
  for (const { role, argument } of programWords(basename(program.text), args)) {
    const { text } = argument;
    if (role === "path") addPath(argument);
    else if (role === "sed-script") paths.push(...sedScriptFiles(text));
    else if (role === "awk-program") paths.push(...awkProgramFiles(text));
    else if (role === "sed-script-if-bsd") {
      try {
        paths.push(...sedScriptFiles(text));
      } catch (error) {
        // BSD sed refuses a script it can't parse, so it touches nothing.
        if (!(error instanceof UnreadableCommand)) throw error;
      }
    }
  }
  return paths;
}

/// Whether a command could write: a redirection that writes into a file
/// (not a device), or any program that isn't one of the read-only ones.
function commandCouldWrite(commands: readonly SimpleCommand[]): boolean {
  return commands.some((command) => {
    const [name] = command.words;
    if (name !== undefined && !READ_ONLY_PROGRAMS.has(literal(name.characters))) return true;
    return command.redirections.some((redirection) => {
      if (!WRITING_REDIRECTIONS.has(redirection.operator)) return false;
      const file = redirectionTarget(redirection);
      return file !== undefined && !DEVICE_PATHS.includes(file);
    });
  });
}

/// The exact file a redirection opens, its target as the shell expands it;
/// undefined for a heredoc's delimiter and a here-string (data), and for
/// `N>&M`, `N<&M`, `>&-` and `<&-`, which duplicate or close a descriptor.
/// Throws when the file can't be named for certain: an unquoted glob, an
/// expansion that could split or glob, or an empty name.
function redirectionTarget({ operator, target }: Redirection): string | undefined {
  if (operator === "<<" || operator === "<<-") return undefined;
  if (operator === "<<<") {
    expandWord(target, false);
    return undefined;
  }
  if (target.some(({ character, quoting }) => quoting === "bare" && /[*?[]/.test(character)))
    unreadable("a redirection to an unquoted glob");
  const file = expandWord(target, true);
  if ((operator === ">&" || operator === "<&") && /^([0-9]+|-)$/.test(file)) return undefined;
  if (file === "") unreadable("a redirection to an empty name");
  return file;
}

/// What a program does with each of its arguments. grep, rg, sed and awk are
/// read by their options; every other program's non-option operands, and
/// the value of any --flag=value, are paths.
function programWords(program: string, args: readonly Argument[]): JudgedWord[] {
  switch (program) {
    case "grep":
    case "egrep":
    case "fgrep":
      return searchWords(parseArguments(args, GREP_OPTIONS));
    case "rg":
      return searchWords(parseArguments(args, RG_OPTIONS));
    case "sed":
      return scriptWords(parseArguments(args, SED_OPTIONS), "sed-script");
    case "awk":
    case "gawk":
      return scriptWords(parseArguments(args, AWK_OPTIONS), "awk-program");
    case "tr":
      // tr reads only its input; its words are character sets.
      return [];
    default:
      return args.filter(({ text }) => !text.startsWith("-") || text.includes("=")).map(asPath);
  }
}

/// grep and rg: the first operand is the pattern unless -e, -f (or rg's
/// --files or --type-list) gave one; the other operands are paths.
function searchWords(parsed: ParsedArguments): JudgedWord[] {
  const patternGiven =
    parsed.values.some(({ kind }) => kind === "pattern" || kind === "pattern-file") ||
    parsed.flags.has("files") ||
    parsed.flags.has("type-list");
  return [
    ...parsed.values.map(({ kind, argument }) => ({ role: OPTION_VALUE_ROLES[kind], argument })),
    ...parsed.operands.map((argument, position): JudgedWord => ({
      role: position === 0 && !patternGiven ? "data" : "path",
      argument,
    })),
  ];
}

/// sed and awk: the first operand is the script unless an option gave one;
/// the other operands are paths.
function scriptWords(parsed: ParsedArguments, scriptRole: "sed-script" | "awk-program"): JudgedWord[] {
  const judged: JudgedWord[] = parsed.values.map(({ kind, argument }) => ({ role: OPTION_VALUE_ROLES[kind], argument }));
  const scriptGiven = parsed.values.some(({ kind }) => OPTION_VALUE_ROLES[kind] === scriptRole || kind.endsWith("-file"));
  const [first, ...rest] = parsed.operands;
  if (scriptGiven || first === undefined) return [...judged, ...parsed.operands.map(asPath)];
  judged.push({ role: scriptRole, argument: first }, ...rest.map(asPath));
  if (parsed.unclaimedSuffix === first && rest[0] !== undefined)
    judged.push({ role: "sed-script-if-bsd", argument: rest[0] });
  return judged;
}

function asPath(argument: Argument): JudgedWord {
  return { role: "path", argument };
}

/// The part of an option argument after one of its characters, as its own
/// value: no tilde in it was written right after an `=` of its own word.
function optionValue(text: string): Argument {
  return { text, bareTildeAfterEquals: false };
}

/// Splits a program's arguments into option values, operands and bare long
/// flags. Options may come anywhere before `--`; a clustered short option
/// that takes a value takes the rest of the cluster, or the next argument.
function parseArguments(args: readonly Argument[], grammar: OptionGrammar): ParsedArguments {
  const values: Array<{ kind: OptionValue; argument: Argument }> = [];
  const operands: Argument[] = [];
  const flags = new Set<string>();
  let unclaimedSuffix: Argument | undefined;
  let optionsEnded = false;
  for (let index = 0; index < args.length; index += 1) {
    const argument = args[index];
    const next = args[index + 1];
    const { text } = argument;
    const takeNext = (kind: OptionValue): void => {
      if (next === undefined) return;
      values.push({ kind, argument: next });
      index += 1;
    };
    if (optionsEnded || text === "-" || !text.startsWith("-")) operands.push(argument);
    else if (text === "--") optionsEnded = true;
    else if (text.startsWith("--")) {
      const equals = text.indexOf("=");
      const name = text.slice(2, equals < 0 ? undefined : equals);
      const kind = grammar.long.get(name) ?? (equals < 0 ? undefined : grammar.longAttached.get(name));
      if (equals >= 0) values.push({ kind: kind ?? "path", argument: optionValue(text.slice(equals + 1)) });
      else if (kind !== undefined) takeNext(kind);
      else flags.add(name);
    } else {
      let at = 1;
      while (at < text.length && !grammar.short.has(text[at])) at += 1;
      const kind = grammar.short.get(text[at] ?? "");
      if (kind === undefined) {
        if (text.includes("=")) values.push({ kind: "path", argument: optionValue(text.slice(text.indexOf("=") + 1)) });
      } else if (at + 1 < text.length) values.push({ kind, argument: optionValue(text.slice(at + 1)) });
      else if (kind !== "suffix") takeNext(kind);
      // A bare -i takes the next argument as its backup suffix only when it
      // is empty or starts with a dot (BSD sed's `-i ''` and `-i .bak`).
      else if (next !== undefined && /^(\.|$)/.test(next.text)) takeNext(kind);
      else unclaimedSuffix = next;
    }
  }
  return { values, operands, flags, unclaimedSuffix };
}

/// An expanded argument judged as a path; the value of a --flag=value
/// argument counts, with a leading `~` taken as home only when it was
/// written unquoted. A bare name is a path in the working folder; a glob is
/// judged by the folder it searches.
function pathCandidate({ text, bareTildeAfterEquals }: Argument): string | undefined {
  const flagValue = text.startsWith("-") && text.includes("=");
  let value = flagValue ? text.slice(text.indexOf("=") + 1) : text;
  if (value === "" || value.includes("://")) return undefined;
  if (flagValue && bareTildeAfterEquals && (value === "~" || value.startsWith("~/")))
    value = homedir() + value.slice(1);
  const glob = value.search(/[*?[]/);
  return glob < 0 ? value : dirname(value.slice(0, glob) + "x");
}

/// A word's text after the shell's expansions: `~` (unquoted, starting the
/// word) and a set `$NAME` or `${NAME}` (unquoted or double-quoted), whose
/// name runs only within the quoting it was written in. Throws for any
/// other expansion; single-quoted and escaped text is literal. Where the
/// shell then splits the word into fields (`splitsIntoFields`: a command's
/// words and redirection targets), also throws when that could change the
/// word's boundaries: an unquoted value with a blank or glob character, or a
/// brace expansion. (A word expanding to nothing is judged by its caller,
/// which knows whether any quoting was written in it.)
function expandWord(word: ShellWord, splitsIntoFields: boolean): string {
  let expanded = "";
  for (let index = 0; index < word.length; index += 1) {
    const { character, quoting, segment } = word[index];
    if (quoting === "single" || quoting === "escaped") expanded += character;
    else if (character === "~" && index === 0 && quoting === "bare" && (word.length === 1 || word[1].character === "/"))
      expanded += homedir();
    else if (character === "`") unreadable("a command substitution");
    else if (character !== "$") expanded += character;
    else {
      let rest = "";
      for (let ahead = index + 1; ahead < word.length; ahead += 1) {
        if (word[ahead].segment !== segment || word[ahead].quoting !== quoting) break;
        rest += word[ahead].character;
      }
      const name = /^\{([A-Za-z_][A-Za-z0-9_]*)\}/.exec(rest) ?? /^([A-Za-z_][A-Za-z0-9_]*)/.exec(rest);
      const value = name === null ? undefined : process.env[name[1]];
      if (name === null || value === undefined) unreadable("a $ expansion that isn't a set variable");
      if (splitsIntoFields && quoting === "bare" && /[\s*?[]/.test(value))
        unreadable("an unquoted expansion that could split or glob");
      expanded += value;
      index += name[0].length;
    }
  }
  // Quoted characters can't open, separate or close a brace expansion.
  const unquoted = word.map(({ character, quoting }) => (quoting === "bare" ? character : "\u0000")).join("");
  if (splitsIntoFields && /(^|[^$])\{[^{}]*(,|\.\.)[^{}]*\}/.test(unquoted)) unreadable("a brace expansion");
  return expanded;
}

function literal(word: ShellWord): string {
  return word.map(({ character }) => character).join("");
}

/// Splits a command into words and operators the way a shell would, keeping
/// how each character was quoted. Throws for an unterminated quote or
/// heredoc, and for a command or process substitution.
function shellTokens(command: string): ShellToken[] {
  const tokens: ShellToken[] = [];
  const heredocs: Heredoc[] = [];
  let word: WordCharacter[] | undefined;
  // Whether any quote or backslash was written in the word, even one that
  // left no character (`""`, `''`): it makes a heredoc delimiter quoted.
  let wordQuoted = false;
  // Numbers each quoted or unquoted run: every quote opens and closes one.
  let segment = 0;
  let delimiterStripsTabs: boolean | undefined;
  const add = (character: string, quoting: Quoting): void => {
    (word ??= []).push({ character, quoting, segment });
  };
  const endWord = (): void => {
    if (word === undefined) return;
    if (delimiterStripsTabs !== undefined) {
      heredocs.push({ delimiter: literal(word), expands: !wordQuoted, stripTabs: delimiterStripsTabs });
      delimiterStripsTabs = undefined;
    }
    tokens.push({ kind: "word", word, quoted: wordQuoted });
    word = undefined;
    wordQuoted = false;
  };
  for (let index = 0; index < command.length; index += 1) {
    const character = command[index];
    const next = command[index + 1];
    if (character === "'") {
      const end = command.indexOf("'", index + 1);
      if (end < 0) unreadable("an unterminated quote");
      word ??= [];
      wordQuoted = true;
      segment += 1;
      for (let quoted = index + 1; quoted < end; quoted += 1) add(command[quoted], "single");
      segment += 1;
      index = end;
    } else if (character === '"') {
      word ??= [];
      wordQuoted = true;
      segment += 1;
      index = doubleQuoted(command, index + 1, add);
      segment += 1;
    } else if (character === "\\") {
      if (next !== "\n") {
        add(next ?? "\\", "escaped");
        wordQuoted = true;
      }
      index += 1;
    } else if (character === "`" || (character === "$" && next === "(")) unreadable("a command substitution");
    else if ((character === "<" || character === ">") && next === "(") unreadable("a process substitution");
    else if (character === " " || character === "\t") endWord();
    else if (character === "#" && word === undefined) {
      // An unquoted # starting a word comments out the rest of the line.
      while (index + 1 < command.length && command[index + 1] !== "\n") index += 1;
    } else if (character === "\n") {
      endWord();
      tokens.push({ kind: "separator", operator: "\n" });
      index = skipHeredocBodies(command, index + 1, heredocs.splice(0)) - 1;
    } else if (";|&()<>".includes(character)) {
      const operator = SHELL_OPERATORS.find((candidate) => command.startsWith(candidate, index)) ?? character;
      if (!REDIRECTION_OPERATORS.has(operator)) {
        endWord();
        tokens.push({ kind: "separator", operator });
      } else {
        // Unquoted digits written right before < or > are the descriptor it redirects.
        const descriptor =
          word !== undefined &&
          word.length > 0 &&
          !wordQuoted &&
          /^[<>]/.test(operator) &&
          word.every(({ character: digit }) => /[0-9]/.test(digit));
        if (descriptor) word = undefined;
        else endWord();
        tokens.push({ kind: "redirection", operator });
        if (operator === "<<" || operator === "<<-") delimiterStripsTabs = operator === "<<-";
      }
      index += operator.length - 1;
    } else add(character, "bare");
  }
  endWord();
  if (heredocs.length > 0) unreadable("an unterminated heredoc");
  return tokens;
}

/// Reads a double-quoted string from `start`, just past its opening quote;
/// returns the index of the closing quote. A backslash escapes only `$`,
/// a backtick, `"`, a backslash or a newline.
function doubleQuoted(command: string, start: number, add: (character: string, quoting: Quoting) => void): number {
  for (let index = start; index < command.length; index += 1) {
    const character = command[index];
    const next = command[index + 1];
    if (character === '"') return index;
    if (character === "\\" && next !== undefined && '$`"\\\n'.includes(next)) {
      if (next !== "\n") add(next, "escaped");
      index += 1;
    } else if (character === "`" || (character === "$" && next === "(")) unreadable("a command substitution");
    else add(character, "double");
  }
  unreadable("an unterminated quote");
}

/// Skips the bodies of the heredocs opened on the line just ended, from
/// `start`; returns where the next line starts. A body is data and runs to
/// its delimiter line. Under an unquoted delimiter a backslash-newline joins
/// two lines before the delimiter is looked for, and each line is expanded
/// like double-quoted text, so it must be readable.
function skipHeredocBodies(command: string, start: number, heredocs: readonly Heredoc[]): number {
  let lineStart = start;
  for (const heredoc of heredocs) {
    for (;;) {
      if (lineStart > command.length) unreadable("an unterminated heredoc");
      let newline = command.indexOf("\n", lineStart);
      let line = command.slice(lineStart, newline < 0 ? command.length : newline);
      lineStart = (newline < 0 ? command.length : newline) + 1;
      while (heredoc.expands && newline >= 0 && /(^|[^\\])(\\\\)*\\$/.test(line)) {
        newline = command.indexOf("\n", lineStart);
        line = line.slice(0, -1) + command.slice(lineStart, newline < 0 ? command.length : newline);
        lineStart = (newline < 0 ? command.length : newline) + 1;
      }
      if ((heredoc.stripTabs ? line.replace(/^\t+/, "") : line) === heredoc.delimiter) break;
      if (heredoc.expands) expandWord(heredocLine(line), false);
      if (newline < 0) unreadable("an unterminated heredoc");
    }
  }
  return lineStart;
}

/// One line of an unquoted heredoc's body as the shell expands it: like
/// double-quoted text, where a backslash escapes only `$`, a backtick or a
/// backslash.
function heredocLine(line: string): ShellWord {
  const word: WordCharacter[] = [];
  for (let index = 0; index < line.length; index += 1) {
    const next = line[index + 1];
    if (line[index] === "\\" && next !== undefined && "$`\\".includes(next)) {
      word.push({ character: next, quoting: "escaped", segment: 0 });
      index += 1;
    } else word.push({ character: line[index], quoting: "double", segment: 0 });
  }
  return word;
}

/// Groups tokens into simple commands, pairing each redirection with its
/// target word. Throws for a redirection with no target.
function simpleCommands(tokens: readonly ShellToken[]): SimpleCommand[] {
  const commands: SimpleCommand[] = [];
  let assignments: ShellWord[] = [];
  let words: CommandWord[] = [];
  let redirections: Redirection[] = [];
  const endCommand = (followedBy: string | undefined): void => {
    if (assignments.length > 0 || words.length > 0 || redirections.length > 0)
      commands.push({ assignments, words, redirections, followedBy });
    assignments = [];
    words = [];
    redirections = [];
  };
  for (let index = 0; index < tokens.length; index += 1) {
    const token = tokens[index];
    if (token.kind === "separator") endCommand(token.operator);
    else if (token.kind === "redirection") {
      const target = tokens[index + 1];
      if (target?.kind !== "word") unreadable("a redirection with no target");
      redirections.push({ operator: token.operator, target: target.word });
      index += 1;
    } else if (words.length > 0 || !/^[A-Za-z_][A-Za-z0-9_]*=/.test(literal(token.word)))
      words.push({ characters: token.word, quoted: token.quoted });
    else assignments.push(token.word);
  }
  endCommand(undefined);
  return commands;
}

/// The files a sed script names: the file of an r, R, w or W command and of
/// the s command's w flag. Throws for the e command and the s command's e
/// flag (they run a shell command) and for a script it can't parse.
function sedScriptFiles(script: string): string[] {
  const files: string[] = [];
  let at = 0;
  const skip = (characters: string): void => {
    while (at < script.length && characters.includes(script[at])) at += 1;
  };
  const skipUntil = (characters: string): void => {
    while (at < script.length && !characters.includes(script[at])) at += 1;
  };
  const fileArgument = (): void => {
    skip(" \t");
    const start = at;
    skipUntil("\n");
    if (at === start) unreadable("a sed file command with no file");
    files.push(script.slice(start, at));
  };
  const delimiterHere = (): string => {
    const delimiter = script[at];
    if (delimiter === undefined || delimiter === "\n" || delimiter === "\\") unreadable("a sed expression with no delimiter");
    at += 1;
    return delimiter;
  };
  const delimited = (delimiter: string, regex: boolean): void => {
    for (; at < script.length && script[at] !== "\n"; at += 1) {
      if (script[at] === "\\") at += 1;
      else if (script[at] === delimiter) {
        at += 1;
        return;
      } else if (regex && script[at] === "[") at = bracketEnd(script, at);
    }
    unreadable("an unterminated sed expression");
  };
  const address = (): boolean => {
    const character = script[at];
    if (character !== undefined && /[0-9]/.test(character)) {
      skip("0123456789");
      if (script[at] === "~") at += 1;
      skip("0123456789");
    } else if (character === "$") at += 1;
    else if (character === "/" || character === "\\") {
      if (character === "\\") at += 1;
      delimited(delimiterHere(), true);
      skip("IM");
    } else return false;
    return true;
  };
  const skipText = (): void => {
    skip(" \t");
    if (script[at] === "\\") at += script[at + 1] === "\n" ? 2 : 1;
    for (;;) {
      const start = at;
      skipUntil("\n");
      const line = script.slice(start, at);
      at += 1;
      if (at >= script.length || !/(^|[^\\])(\\\\)*\\$/.test(line)) return;
    }
  };
  for (skip(" \t\n;"); at < script.length; skip(" \t\n;")) {
    if (address()) {
      skip(" \t");
      if (script[at] === ",") {
        at += 1;
        skip(" \t");
        if (script[at] === "+" || script[at] === "~") {
          at += 1;
          skip("0123456789");
        } else if (!address()) unreadable("a sed address range with no end");
      }
    }
    skip(" \t!");
    const command = script[at];
    at += 1;
    if (command === undefined) unreadable("a sed address with no command");
    else if ("{}=dDgGhHnNpPxzF".includes(command)) continue;
    else if (command === "#") skipUntil("\n");
    else if (":btTv".includes(command)) {
      skip(" \t");
      skipUntil(";\n}");
    } else if ("qQlL".includes(command)) {
      skip(" \t");
      skip("0123456789");
    } else if ("aic".includes(command)) skipText();
    else if ("rRwW".includes(command)) fileArgument();
    else if (command === "y") {
      const delimiter = delimiterHere();
      delimited(delimiter, false);
      delimited(delimiter, false);
    } else if (command === "s") {
      const delimiter = delimiterHere();
      delimited(delimiter, true);
      delimited(delimiter, false);
      for (let flag = script[at]; flag !== undefined && /[0-9gpiImMew]/.test(flag); flag = script[at]) {
        if (flag === "e") unreadable("the sed s command's e flag, which runs a shell command");
        at += 1;
        if (flag === "w") fileArgument();
      }
    } else if (command === "e") unreadable("the sed e command, which runs a shell command");
    else unreadable(`the sed command ${command}`);
  }
  return files;
}

/// The files an awk program names: a print or printf redirected with `>` or
/// `>>` to a string, and getline's input from a string. Throws for a pipe,
/// system(), a gawk @ directive, and input or output redirected to anything
/// but a plain string.
function awkProgramFiles(program: string): string[] {
  const files: string[] = [];
  let at = 0;
  let regexAllowed = true;
  let depth = 0;
  let printDepth: number | undefined;
  const skipBlanks = (): void => {
    at = skipAwkBlanks(program, at);
  };
  const stringLiteral = (): AwkString => {
    const string = awkString(program, at);
    at = string.end;
    return string;
  };
  const skipRegex = (): void => {
    at = awkRegexEnd(program, at);
  };
  while (at < program.length) {
    const character = program[at];
    const next = program[at + 1] ?? "";
    if (character === " " || character === "\t") at += 1;
    else if (character === "\\" && next === "\n") at += 2;
    else if (character === "#") while (at < program.length && program[at] !== "\n") at += 1;
    else if ("\n;{}".includes(character)) {
      printDepth = undefined;
      regexAllowed = true;
      at += 1;
    } else if (character === '"') {
      stringLiteral();
      regexAllowed = false;
    } else if (character === "/" && regexAllowed) {
      skipRegex();
      regexAllowed = false;
    } else if (/[A-Za-z_]/.test(character)) {
      const start = at;
      while (/[A-Za-z0-9_]/.test(program[at] ?? "")) at += 1;
      const name = program.slice(start, at);
      skipBlanks();
      if (name === "system" && program[at] === "(") unreadable("awk's system(), which runs a shell command");
      if (name === "print" || name === "printf") printDepth = depth;
      if (name === "getline") {
        // Looked ahead, not consumed: the target and the input are still
        // scanned as usual afterwards.
        const input = awkGetlineInput(program, at);
        if (input !== undefined) files.push(input);
      }
      regexAllowed = AWK_REGEX_KEYWORDS.has(name);
    } else if (/[0-9.]/.test(character)) {
      while (/[0-9.eE]/.test(program[at] ?? "")) at += 1;
      regexAllowed = false;
    } else if (character === "|") {
      if (next !== "|") unreadable("an awk pipe, which runs a shell command");
      at += 2;
      regexAllowed = true;
    } else if (character === ">" && next !== "=" && printDepth === depth) {
      // Unparenthesized in a print statement, > is a redirection.
      at += next === ">" ? 2 : 1;
      skipBlanks();
      if (program[at] !== '"') unreadable("awk output sent to a name that isn't a plain string");
      const { text, escaped } = stringLiteral();
      skipBlanks();
      if (escaped || text === "" || !/^[;\n}#]?$/.test(program[at] ?? ""))
        unreadable("awk output sent to a name it can't read");
      files.push(text);
    } else if (character === "@") unreadable("a gawk @ directive");
    else if ((character === "+" || character === "-") && next === character) at += 2;
    else {
      if (character === "(") depth += 1;
      if (character === ")") depth -= 1;
      regexAllowed = character !== ")" && character !== "]" && character !== "$";
      at += 1;
    }
  }
  return files;
}

/// An awk string literal: its text (escapes taken as the escaped character),
/// whether it had any escape, and the index just past its closing quote.
type AwkString = { readonly text: string; readonly escaped: boolean; readonly end: number };

/// Reads the awk string literal whose opening quote is at `start`.
function awkString(program: string, start: number): AwkString {
  let text = "";
  let escaped = false;
  for (let at = start + 1; at < program.length && program[at] !== "\n"; at += 1) {
    if (program[at] === '"') return { text, escaped, end: at + 1 };
    if (program[at] === "\\") {
      escaped = true;
      at += 1;
    }
    text += program[at] ?? "";
  }
  unreadable("an unterminated awk string");
}

/// Skips awk blanks from `start`, including a backslash-newline, which
/// continues the line, as the main scanner does.
function skipAwkBlanks(program: string, start: number): number {
  let at = start;
  for (;;) {
    if (program[at] === " " || program[at] === "\t") at += 1;
    else if (program[at] === "\\" && program[at + 1] === "\n") at += 2;
    else return at;
  }
}

/// The file a `getline` (ending just before `start`) reads by its input
/// redirection `getline [target] < file`, or undefined when it has none. In
/// awk's grammar a `<` right after getline and its target is always that
/// redirection. Throws when the file isn't a plain string on its own (a
/// variable, an expression, an escape, a concatenation), since which file it
/// reads can't be read here.
function awkGetlineInput(program: string, start: number): string | undefined {
  let at = skipAwkBlanks(program, awkGetlineTargetEnd(program, skipAwkBlanks(program, start)));
  if (program[at] !== "<" || program[at + 1] === "=") return undefined;
  at = skipAwkBlanks(program, at + 1);
  if (program[at] !== '"') unreadable("awk getline reading a name that isn't a plain string");
  const input = awkString(program, at);
  const following = program[skipAwkBlanks(program, input.end)] ?? "";
  if (input.escaped || input.text === "" || /[A-Za-z0-9_$(".]/.test(following))
    unreadable("awk getline reading a name it can't read");
  return input.text;
}

/// Where getline's optional target, starting at `start`, ends: a variable,
/// an array element `name[...]`, or a field `$N`, `$name`, `$(...)`.
function awkGetlineTargetEnd(program: string, start: number): number {
  let at = start;
  if (program[at] === "$") {
    at = skipAwkBlanks(program, at + 1);
    if (program[at] === "(") return awkBalancedEnd(program, at, "(", ")");
  }
  const name = /^(?:[A-Za-z_][A-Za-z0-9_]*|[0-9]+)/.exec(program.slice(at));
  if (name === null) return at;
  at += name[0].length;
  const subscript = skipAwkBlanks(program, at);
  return program[subscript] === "[" ? awkBalancedEnd(program, subscript, "[", "]") : at;
}

/// The index just past the `close` matching the `open` at `start`, skipping
/// strings, regular expressions and comments; newlines inside the brackets
/// are part of them (awk continues a subscript or a parenthesized expression
/// across lines). As in the main scanner, a `/` opens a regular expression
/// only where no operand comes before it; after one it divides. Throws when
/// it is never closed.
function awkBalancedEnd(program: string, start: number, open: string, close: string): number {
  let depth = 0;
  let operandBefore = false;
  for (let at = start; at < program.length; at += 1) {
    const character = program[at];
    if (character === " " || character === "\t" || character === "\n") continue;
    if (character === '"') {
      at = awkString(program, at).end - 1;
      operandBefore = true;
    } else if (character === "/" && !operandBefore) {
      at = awkRegexEnd(program, at) - 1;
      operandBefore = true;
    } else if (character === "#") while (at + 1 < program.length && program[at + 1] !== "\n") at += 1;
    // `++` and `--` keep whatever came before, as in the main scanner: after
    // a postfix `i++` a `/` still divides. So does a backslash-newline, which
    // only continues the line (the loop's own step skips its newline).
    else if ((character === "+" || character === "-") && program[at + 1] === character) at += 1;
    else if (character === "\\" && program[at + 1] === "\n") at += 1;
    else if (character === open) {
      depth += 1;
      operandBefore = false;
    } else if (character === close) {
      depth -= 1;
      if (depth === 0) return at + 1;
      operandBefore = true;
    } else operandBefore = /[A-Za-z0-9_.)\]]/.test(character);
  }
  unreadable("an unterminated awk expression");
}

/// The index just past the `/` closing the awk regular expression opened at
/// `start`; a backslash escapes the next character and a `/` inside a
/// bracket expression is part of it. Throws when it isn't closed on its line.
function awkRegexEnd(program: string, start: number): number {
  for (let at = start + 1; at < program.length && program[at] !== "\n"; at += 1) {
    if (program[at] === "\\") at += 1;
    else if (program[at] === "[") at = bracketEnd(program, at);
    else if (program[at] === "/") return at + 1;
  }
  unreadable("an unterminated awk regular expression");
}

/// The index of the `]` closing the bracket expression opened at `start`; a
/// leading `]` (or `^]`) and a `[:class:]` are inside it.
function bracketEnd(text: string, start: number): number {
  let at = start + 1;
  if (text[at] === "^") at += 1;
  if (text[at] === "]") at += 1;
  for (; at < text.length && text[at] !== "\n"; at += 1) {
    if (text[at] === "[" && /[:.=]/.test(text[at + 1] ?? "")) {
      const close = text.indexOf(`${text[at + 1]}]`, at + 2);
      if (close < 0) break;
      at = close + 1;
    } else if (text[at] === "]") return at;
  }
  unreadable("an unterminated bracket expression");
}

/// The additionalDirectories the owner's and the project's own Claude
/// settings grant: the Router adds to them and never drops one.
function ownedAdditionalDirectories(cwd: string): string[] {
  const home = homedir();
  const sources: Array<[string, string]> = [
    [join(home, ".claude", "settings.json"), home],
    [join(home, ".claude", "settings.local.json"), home],
    [join(cwd, ".claude", "settings.json"), cwd],
    [join(cwd, ".claude", "settings.local.json"), cwd],
  ];
  const directories: string[] = [];
  for (const [file, base] of sources) {
    if (!existsSync(file)) continue;
    let settings: unknown;
    try {
      settings = JSON.parse(readFileSync(file, "utf8"));
    } catch {
      continue;
    }
    const permissions = isRecord(settings) ? settings.permissions : undefined;
    const granted = isRecord(permissions) ? permissions.additionalDirectories : undefined;
    if (!Array.isArray(granted)) continue;
    for (const entry of granted) {
      if (typeof entry !== "string") continue;
      try {
        const word = [...entry].map((character) => ({ character, quoting: "bare" as const, segment: 0 }));
        directories.push(resolve(base, expandWord(word, false)));
      } catch (error) {
        if (!(error instanceof UnreadableCommand)) throw error;
      }
    }
  }
  return directories;
}

/// The path through every symlink in its existing part, with the absent rest
/// appended, so a file about to be written resolves through its folder.
/// Undefined when something present can't be resolved (a dangling or
/// unreadable symlink): a write would follow it to a place this can't see.
function canonical(path: string): string | undefined {
  const absent: string[] = [];
  let existing = resolve(path);
  for (;;) {
    try {
      return [realpathSync(existing), ...absent.reverse()].reduce((left, right) => join(left, right));
    } catch {
      if (isPresent(existing)) return undefined;
      const parent = dirname(existing);
      if (parent === existing) return undefined;
      absent.push(basename(existing));
      existing = parent;
    }
  }
}

/// Whether a directory entry exists, even one that is a dangling symlink.
function isPresent(path: string): boolean {
  try {
    lstatSync(path);
    return true;
  } catch {
    return false;
  }
}

function under(path: string, root: string): boolean {
  return path === root || path.startsWith(root.endsWith("/") ? root : `${root}/`);
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

main();
