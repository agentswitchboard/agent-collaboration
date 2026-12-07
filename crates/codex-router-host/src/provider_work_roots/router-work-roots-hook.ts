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
// Input this hook can't read for certain is answered "ask".
//
// A Bash command is read the way a shell reads it: each character keeps how
// it was quoted, redirections are operators, and grep, rg, sed and awk are
// read by their own arguments (a search pattern is data; a sed or awk script
// is scanned for the files it touches).

import { existsSync, lstatSync, readFileSync, realpathSync } from "node:fs";
import { homedir } from "node:os";
import { basename, dirname, isAbsolute, join, resolve } from "node:path";

type HookAnswer = { readonly ask: false } | { readonly ask: true; readonly reason: string };

const DEVICE_PATHS = ["/dev/null", "/dev/stdin", "/dev/stdout", "/dev/stderr", "/dev/tty"];
/// Programs that only read and print, run from any folder without asking
/// when nothing is redirected (D1 R18: a write or a shell command outside
/// asks; these write nothing).
const READ_ONLY_PROGRAMS = new Set([
  "ls", "cat", "head", "tail", "wc", "grep", "rg", "stat", "file", "pwd", "echo",
  "printf", "which", "true", "false", "test", "du", "cd",
]);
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
type WordCharacter = { readonly character: string; readonly quoting: Quoting };
type ShellWord = readonly WordCharacter[];
/// One shell token: a word, a command separator, or a redirection operator
/// (the file-descriptor number written before it dropped).
type ShellToken =
  | { readonly kind: "word"; readonly word: ShellWord }
  | { readonly kind: "separator" }
  | { readonly kind: "redirection"; readonly operator: string };
type Redirection = { readonly operator: string; readonly target: ShellWord };
/// One simple command: the NAME=value assignments before its command word,
/// its words, and its redirections.
type SimpleCommand = {
  readonly assignments: readonly ShellWord[];
  readonly words: readonly ShellWord[];
  readonly redirections: readonly Redirection[];
};
/// A heredoc whose body starts on the next line.
type Heredoc = { readonly delimiter: string; readonly expands: boolean; readonly stripTabs: boolean };

/// What a program does with one of its words. `sed-script-if-bsd` is the
/// script BSD sed runs when it took the word before as `-i`'s backup suffix.
type WordRole = "path" | "data" | "sed-script" | "sed-script-if-bsd" | "awk-program";
type JudgedWord = { readonly role: WordRole; readonly word: ShellWord };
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
  readonly values: ReadonlyArray<{ readonly kind: OptionValue; readonly word: ShellWord }>;
  readonly operands: readonly ShellWord[];
  readonly flags: ReadonlySet<string>;
  /// The word after a bare `-i`/`-I` not taken as a backup suffix (BSD sed takes it).
  readonly unclaimedSuffix: ShellWord | undefined;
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
/// After `getline`: an optional target (a variable, an array element, or a
/// field `$N`, `$name`, `$(...)`), then `<` and a string, the file it reads.
/// Anywhere else in awk, `<` is a comparison.
const AWK_GETLINE_FROM_STRING =
  /^(?:\$[ \t]*(?:[0-9]+|[A-Za-z_][A-Za-z0-9_]*|\([^)\n]*\))|[A-Za-z_][A-Za-z0-9_]*(?:[ \t]*\[[^\]\n]*\])?)?[ \t]*<(?!=)[ \t]*(?=")/;

/// Thrown for input the hook can't read for certain; answered ask.
class UnreadableCommand extends Error {}

function unreadable(what: string): never {
  throw new UnreadableCommand(what);
}

function main(): void {
  let answer: HookAnswer;
  try {
    answer = decide(process.argv[2], readFileSync(0, "utf8"));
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

function decide(rootsArgument: string | undefined, stdin: string): HookAnswer {
  const routerRoots: unknown = JSON.parse(rootsArgument ?? "");
  if (!Array.isArray(routerRoots) || !routerRoots.every((root) => typeof root === "string"))
    return { ask: true, reason: "the Router's work-roots hook was started without its roots" };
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
  const outside = named.paths.find((path) => {
    if (DEVICE_PATHS.includes(path)) return false;
    const resolved = canonical(path);
    return resolved === undefined || !roots.some((root) => under(resolved, root));
  });
  return outside === undefined
    ? { ask: false }
    : { ask: true, reason: `${outside} is outside the Router's work roots for this session` };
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
      return {
        paths: commands.flatMap(commandPaths).map((path) => resolve(cwd, path)),
        couldWrite: commandCouldWrite(commands),
      };
    }
    default:
      return { paths: [], couldWrite: false };
  }
}

/// Every path a simple command names, unresolved: each redirection target
/// that is a file, the command word when it is a path, and the words its
/// program takes as paths (or the files its sed or awk script touches).
function commandPaths(command: SimpleCommand): string[] {
  const paths: string[] = [];
  const addPath = (word: ShellWord): void => {
    const candidate = pathCandidate(word);
    if (candidate !== undefined) paths.push(candidate);
  };
  for (const redirection of command.redirections) {
    const file = redirectionFile(redirection);
    if (file !== undefined) addPath(file);
  }
  // An assignment's value is expanded too, so it must be readable.
  for (const assignment of command.assignments) expandWord(assignment.slice(literal(assignment).indexOf("=") + 1));
  const [name, ...args] = command.words;
  if (name === undefined) return paths;
  const program = expandWord(name);
  // A command named by a path is still a path it runs.
  if (program.includes("/")) addPath(name);
  for (const { role, word } of programWords(basename(program), args)) {
    if (role === "path") addPath(word);
    else if (role === "data") expandWord(word);
    else if (role === "sed-script") paths.push(...sedScriptFiles(expandWord(word)));
    else if (role === "awk-program") paths.push(...awkProgramFiles(expandWord(word)));
    else {
      try {
        paths.push(...sedScriptFiles(expandWord(word)));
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
    if (name !== undefined && !READ_ONLY_PROGRAMS.has(literal(name))) return true;
    return command.redirections.some((redirection) => {
      if (!WRITING_REDIRECTIONS.has(redirection.operator)) return false;
      const file = redirectionFile(redirection);
      return file !== undefined && !DEVICE_PATHS.includes(pathCandidate(file) ?? "");
    });
  });
}

/// The word a redirection names as a file, or undefined: a heredoc's
/// delimiter and a here-string are data, and `N>&M`, `N<&M`, `>&-` and `<&-`
/// duplicate or close a descriptor.
function redirectionFile({ operator, target }: Redirection): ShellWord | undefined {
  if (operator === "<<" || operator === "<<-") return undefined;
  if (operator === "<<<") {
    expandWord(target);
    return undefined;
  }
  if ((operator === ">&" || operator === "<&") && /^([0-9]+|-)$/.test(literal(target))) return undefined;
  return target;
}

/// What a program does with each of its arguments. grep, rg, sed and awk are
/// read by their options; every other program's non-option operands, and
/// the value of any --flag=value, are paths.
function programWords(program: string, args: readonly ShellWord[]): JudgedWord[] {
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
    default:
      return args
        .filter((word) => !literal(word).startsWith("-") || literal(word).includes("="))
        .map((word) => ({ role: "path", word }));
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
    ...parsed.values.map(({ kind, word }) => ({ role: OPTION_VALUE_ROLES[kind], word })),
    ...parsed.operands.map((word, position): JudgedWord => ({
      role: position === 0 && !patternGiven ? "data" : "path",
      word,
    })),
  ];
}

/// sed and awk: the first operand is the script unless an option gave one;
/// the other operands are paths.
function scriptWords(parsed: ParsedArguments, scriptRole: "sed-script" | "awk-program"): JudgedWord[] {
  const judged: JudgedWord[] = parsed.values.map(({ kind, word }) => ({ role: OPTION_VALUE_ROLES[kind], word }));
  const scriptGiven = parsed.values.some(({ kind }) => OPTION_VALUE_ROLES[kind] === scriptRole || kind.endsWith("-file"));
  const [first, ...rest] = parsed.operands;
  if (scriptGiven || first === undefined) return [...judged, ...parsed.operands.map(asPath)];
  judged.push({ role: scriptRole, word: first }, ...rest.map(asPath));
  if (parsed.unclaimedSuffix === first && rest[0] !== undefined)
    judged.push({ role: "sed-script-if-bsd", word: rest[0] });
  return judged;
}

function asPath(word: ShellWord): JudgedWord {
  return { role: "path", word };
}

/// Splits a program's arguments into option values, operands and bare long
/// flags. Options may come anywhere before `--`; a clustered short option
/// that takes a value takes the rest of the cluster, or the next word.
function parseArguments(args: readonly ShellWord[], grammar: OptionGrammar): ParsedArguments {
  const values: Array<{ kind: OptionValue; word: ShellWord }> = [];
  const operands: ShellWord[] = [];
  const flags = new Set<string>();
  let unclaimedSuffix: ShellWord | undefined;
  let optionsEnded = false;
  for (let index = 0; index < args.length; index += 1) {
    const word = args[index];
    const next = args[index + 1];
    const text = literal(word);
    const takeNext = (kind: OptionValue): void => {
      if (next === undefined) return;
      values.push({ kind, word: next });
      index += 1;
    };
    if (optionsEnded || text === "-" || !text.startsWith("-")) operands.push(word);
    else if (text === "--") optionsEnded = true;
    else if (text.startsWith("--")) {
      const equals = text.indexOf("=");
      const name = text.slice(2, equals < 0 ? undefined : equals);
      const kind = grammar.long.get(name) ?? (equals < 0 ? undefined : grammar.longAttached.get(name));
      if (equals >= 0) values.push({ kind: kind ?? "path", word: word.slice(equals + 1) });
      else if (kind !== undefined) takeNext(kind);
      else flags.add(name);
    } else {
      let at = 1;
      while (at < text.length && !grammar.short.has(text[at])) at += 1;
      const kind = grammar.short.get(text[at] ?? "");
      if (kind === undefined) {
        if (text.includes("=")) values.push({ kind: "path", word: word.slice(text.indexOf("=") + 1) });
      } else if (at + 1 < text.length) values.push({ kind, word: word.slice(at + 1) });
      else if (kind !== "suffix") takeNext(kind);
      // A bare -i takes the next word as its backup suffix only when that
      // word is empty or starts with a dot (BSD sed's `-i ''` and `-i .bak`).
      else if (next !== undefined && /^(\.|$)/.test(literal(next))) takeNext(kind);
      else unclaimedSuffix = next;
    }
  }
  return { values, operands, flags, unclaimedSuffix };
}

/// A word that names a path, expanded; the value of a --flag=value word
/// counts. A bare name is a path in the working folder.
function pathCandidate(word: ShellWord): string | undefined {
  const text = literal(word);
  const value = text.startsWith("-") && text.includes("=") ? word.slice(text.indexOf("=") + 1) : word;
  if (value.length === 0 || literal(value).includes("://")) return undefined;
  const expanded = expandWord(value);
  // A glob is judged by the folder it searches.
  const glob = expanded.search(/[*?[]/);
  return glob < 0 ? expanded : dirname(expanded.slice(0, glob) + "x");
}

/// A word's text after the shell's expansions: `~` (unquoted, starting the
/// word) and a set `$NAME` or `${NAME}` (unquoted or double-quoted). Throws
/// for any other expansion. Single-quoted and escaped text is literal.
function expandWord(word: ShellWord): string {
  let expanded = "";
  for (let index = 0; index < word.length; index += 1) {
    const { character, quoting } = word[index];
    if (quoting === "single" || quoting === "escaped") expanded += character;
    else if (character === "~" && index === 0 && quoting === "bare" && (word.length === 1 || word[1].character === "/"))
      expanded += homedir();
    else if (character === "`") unreadable("a command substitution");
    else if (character !== "$") expanded += character;
    else {
      let rest = "";
      for (let ahead = index + 1; ahead < word.length && word[ahead].quoting !== "single" && word[ahead].quoting !== "escaped"; ahead += 1)
        rest += word[ahead].character;
      const name = /^\{([A-Za-z_][A-Za-z0-9_]*)\}/.exec(rest) ?? /^([A-Za-z_][A-Za-z0-9_]*)/.exec(rest);
      const value = name === null ? undefined : process.env[name[1]];
      if (name === null || value === undefined) unreadable("a $ expansion that isn't a set variable");
      expanded += value;
      index += name[0].length;
    }
  }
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
  let delimiterStripsTabs: boolean | undefined;
  const add = (character: string, quoting: Quoting): void => {
    (word ??= []).push({ character, quoting });
  };
  const endWord = (): void => {
    if (word === undefined) return;
    if (delimiterStripsTabs !== undefined) {
      heredocs.push({ delimiter: literal(word), expands: !wordQuoted, stripTabs: delimiterStripsTabs });
      delimiterStripsTabs = undefined;
    }
    tokens.push({ kind: "word", word });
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
      for (let quoted = index + 1; quoted < end; quoted += 1) add(command[quoted], "single");
      index = end;
    } else if (character === '"') {
      word ??= [];
      wordQuoted = true;
      index = doubleQuoted(command, index + 1, add);
    } else if (character === "\\") {
      if (next !== "\n") {
        add(next ?? "\\", "escaped");
        wordQuoted = true;
      }
      index += 1;
    } else if (character === "`" || (character === "$" && next === "(")) unreadable("a command substitution");
    else if ((character === "<" || character === ">") && next === "(") unreadable("a process substitution");
    else if (character === " " || character === "\t") endWord();
    else if (character === "\n") {
      endWord();
      tokens.push({ kind: "separator" });
      index = skipHeredocBodies(command, index + 1, heredocs.splice(0)) - 1;
    } else if (";|&()<>".includes(character)) {
      const operator = SHELL_OPERATORS.find((candidate) => command.startsWith(candidate, index)) ?? character;
      if (!REDIRECTION_OPERATORS.has(operator)) {
        endWord();
        tokens.push({ kind: "separator" });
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
/// its delimiter line; one under an unquoted delimiter is expanded like
/// double-quoted text, so it must be readable.
function skipHeredocBodies(command: string, start: number, heredocs: readonly Heredoc[]): number {
  let lineStart = start;
  for (const heredoc of heredocs) {
    for (;;) {
      if (lineStart > command.length) unreadable("an unterminated heredoc");
      const newline = command.indexOf("\n", lineStart);
      const lineEnd = newline < 0 ? command.length : newline;
      const line = command.slice(lineStart, lineEnd);
      lineStart = lineEnd + 1;
      if ((heredoc.stripTabs ? line.replace(/^\t+/, "") : line) === heredoc.delimiter) break;
      if (heredoc.expands) expandWord(heredocLine(line));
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
      word.push({ character: next, quoting: "escaped" });
      index += 1;
    } else word.push({ character: line[index], quoting: "double" });
  }
  return word;
}

/// Groups tokens into simple commands, pairing each redirection with its
/// target word. Throws for a redirection with no target.
function simpleCommands(tokens: readonly ShellToken[]): SimpleCommand[] {
  const commands: SimpleCommand[] = [];
  let assignments: ShellWord[] = [];
  let words: ShellWord[] = [];
  let redirections: Redirection[] = [];
  const endCommand = (): void => {
    if (assignments.length > 0 || words.length > 0 || redirections.length > 0)
      commands.push({ assignments, words, redirections });
    assignments = [];
    words = [];
    redirections = [];
  };
  for (let index = 0; index < tokens.length; index += 1) {
    const token = tokens[index];
    if (token.kind === "separator") endCommand();
    else if (token.kind === "redirection") {
      const target = tokens[index + 1];
      if (target?.kind !== "word") unreadable("a redirection with no target");
      redirections.push({ operator: token.operator, target: target.word });
      index += 1;
    } else if (words.length > 0 || !/^[A-Za-z_][A-Za-z0-9_]*=/.test(literal(token.word))) words.push(token.word);
    else assignments.push(token.word);
  }
  endCommand();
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
/// `>>` to a string, and getline from a string. Throws for a pipe, system(),
/// a gawk @ directive, and output redirected to anything but a plain string.
function awkProgramFiles(program: string): string[] {
  const files: string[] = [];
  let at = 0;
  let regexAllowed = true;
  let depth = 0;
  let printDepth: number | undefined;
  const skipBlanks = (): void => {
    while (program[at] === " " || program[at] === "\t") at += 1;
  };
  const stringLiteral = (): { readonly text: string; readonly escaped: boolean } => {
    let text = "";
    let escaped = false;
    for (at += 1; at < program.length && program[at] !== "\n"; at += 1) {
      if (program[at] === '"') {
        at += 1;
        return { text, escaped };
      }
      if (program[at] === "\\") {
        escaped = true;
        at += 1;
      }
      text += program[at] ?? "";
    }
    unreadable("an unterminated awk string");
  };
  const skipRegex = (): void => {
    for (at += 1; at < program.length && program[at] !== "\n"; at += 1) {
      if (program[at] === "\\") at += 1;
      else if (program[at] === "[") at = bracketEnd(program, at);
      else if (program[at] === "/") {
        at += 1;
        return;
      }
    }
    unreadable("an unterminated awk regular expression");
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
        // Looked ahead, not consumed: the target and the string are still
        // scanned as usual afterwards.
        const input = AWK_GETLINE_FROM_STRING.exec(program.slice(at));
        if (input !== null) {
          const resume = at;
          at += input[0].length;
          const { text, escaped } = stringLiteral();
          if (!escaped && text !== "") files.push(text);
          at = resume;
        }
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
        directories.push(resolve(base, expandWord([...entry].map((character) => ({ character, quoting: "bare" })))));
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
