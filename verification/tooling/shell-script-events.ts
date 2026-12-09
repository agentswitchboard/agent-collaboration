/**
 * Lexes a workflow step's bash `run:` script into one ordered stream of events
 * (pq-cryptography/DEL-03 F8, Verifier O1): simple commands with the operators on both sides,
 * the reserved words that open and close compound commands, loop and `case` headers, function
 * definitions and subshell parentheses. Command substitutions are lexed where they occur and
 * their commands marked; an array assignment `name=(…)` stays one word. The control-flow walk
 * (`shell-control-flow.ts`) gives the stream its structure.
 */

/** One step's `run:` script with the workflow line each script line came from. */
export interface RunBlock {
  readonly file: string;
  readonly lines: readonly { readonly line: number; readonly text: string }[];
}

/** A simple shell command: its words and the operators around it. */
export interface ShellCommand {
  readonly line: number;
  readonly words: readonly string[];
  /** The operator before it (`&&`, `||`, `|`, `;`, `&`); `;` after a newline. */
  readonly previous: string;
  /** The operator after it (`&&`, `||`, `|`, `;`, `&`, `(`, `)`), or `end`. */
  readonly next: string;
  readonly negated: boolean;
  /** Inside a `$(…)` or backtick substitution. */
  readonly inSubstitution: boolean;
}

export const reservedWords = [
  "if",
  "then",
  "elif",
  "else",
  "fi",
  "while",
  "until",
  "do",
  "done",
  "esac",
  "{",
  "}",
] as const;
export type ReservedWord = (typeof reservedWords)[number];

/**
 * `negated` on an opening event is a leading `!`: the compound command it opens has its failure
 * inverted, so `errexit` does not apply inside it (Verifier RC2).
 */
export type ShellEvent =
  | { readonly kind: "command"; readonly command: ShellCommand }
  | {
      readonly kind: "reserved";
      readonly line: number;
      readonly word: ReservedWord;
      readonly negated: boolean;
    }
  /** `for NAME in …` / `select NAME in …`; `*` when the loop variable is not a plain name. */
  | {
      readonly kind: "loop-header";
      readonly line: number;
      readonly variable: string;
      readonly negated: boolean;
    }
  | { readonly kind: "case-header"; readonly line: number; readonly negated: boolean }
  | { readonly kind: "function-definition"; readonly line: number; readonly name: string }
  | { readonly kind: "subshell-open"; readonly line: number; readonly negated: boolean }
  | { readonly kind: "close-parenthesis"; readonly line: number };

/** An arithmetic expansion `$((…))` / `$[…]`, its expression encoded so the word stays one token. */
export const arithmeticExpansionPattern = /__ARITHMETIC_([A-Za-z0-9%]*)__/g;
/** An arithmetic command `((…))`, which can assign any variable. */
export const arithmeticCommandPattern = /__ARITHMETIC_COMMAND_([A-Za-z0-9%]*)__/;

/** Encodes every character but letters and digits as `%XXXX`, so it lexes as one word. */
function encodeExpression(expression: string): string {
  let encoded = "";
  for (let index = 0; index < expression.length; index++) {
    const character = expression[index] ?? "";
    encoded += /[A-Za-z0-9]/.test(character)
      ? character
      : `%${expression.charCodeAt(index).toString(16).padStart(4, "0")}`;
  }
  return encoded;
}

/** The expression `encodeExpression` encoded. */
export function decodeExpression(encoded: string): string {
  return encoded.replace(/%([0-9a-f]{4})/g, (_match, hex: string) =>
    String.fromCharCode(Number.parseInt(hex, 16)),
  );
}

function closingBracket(text: string, open: number): number {
  let depth = 0;
  for (let index = open; index < text.length; index++) {
    if (text[index] === "[") depth++;
    else if (text[index] === "]" && --depth === 0) return index;
  }
  throw new Error(`unterminated $[ in: ${text}`);
}

const operators = new Set(["&&", "||", "|", ";", "&"]);
/** After these a newline does not end the command list. */
const continuingTokens = new Set(["&&", "||", "|", ";", "("]);

/** Numbers substitutions across one step, so no two substitutions compare equal. */
export interface SubstitutionCounter {
  next: number;
}

function closingParenthesis(text: string, open: number): number {
  let depth = 0;
  let quote: string | undefined;
  for (let index = open; index < text.length; index++) {
    const character = text[index];
    if (quote === "'") {
      if (character === "'") quote = undefined;
      continue;
    }
    if (character === "\\") {
      index++;
      continue;
    }
    if (character === "'" && quote === undefined) quote = "'";
    else if (character === '"') quote = quote === '"' ? undefined : '"';
    else if (character === "(") depth++;
    else if (character === ")" && --depth === 0) return index;
  }
  throw new Error(`unterminated $( in: ${text}`);
}

function closingBacktick(text: string, open: number): number {
  for (let index = open + 1; index < text.length; index++) {
    if (text[index] === "\\") index++;
    else if (text[index] === "`") return index;
  }
  throw new Error(`unterminated backtick in: ${text}`);
}

/**
 * Replaces each substitution with a numbered placeholder and lexes its content. Arithmetic
 * `$((…))`, `$[…]` and the `((…))` command keep their expression, encoded, so equal expressions
 * compare equal and their variables can be read back (Verifier RC1). Single-quoted text is
 * copied as written.
 */
function extractSubstitutions(
  text: string,
  line: number,
  counter: SubstitutionCounter,
): { outer: string; substitutions: Map<number, ShellEvent[]> } {
  const substitutions = new Map<number, ShellEvent[]>();
  let outer = "";
  let single = false;
  for (let index = 0; index < text.length; index++) {
    const character = text[index] ?? "";
    if (single) {
      outer += character;
      if (character === "'") single = false;
      continue;
    }
    if (character === "\\") {
      outer += character + (text[index + 1] ?? "");
      index++;
    } else if (character === "'" && !insideDoubleQuotes(outer)) {
      single = true;
      outer += character;
    } else if (character === "$" && text.slice(index + 1, index + 3) === "((") {
      const end = closingParenthesis(text, index + 1);
      outer += `__ARITHMETIC_${encodeExpression(text.slice(index + 3, end - 1))}__`;
      index = end;
    } else if (character === "$" && text[index + 1] === "[") {
      const end = closingBracket(text, index + 1);
      outer += `__ARITHMETIC_${encodeExpression(text.slice(index + 2, end))}__`;
      index = end;
    } else if (character === "(" && text[index + 1] === "(" && !insideDoubleQuotes(outer)) {
      const end = closingParenthesis(text, index);
      outer += ` __ARITHMETIC_COMMAND_${encodeExpression(text.slice(index + 2, end - 1))}__ `;
      index = end;
    } else if ((character === "$" && text[index + 1] === "(") || character === "`") {
      const backtick = character === "`";
      const end = backtick ? closingBacktick(text, index) : closingParenthesis(text, index + 1);
      const inner = text.slice(index + (backtick ? 1 : 2), end);
      const number = counter.next++;
      substitutions.set(number, shellEvents(inner, line, counter, true));
      outer += `__SUBSTITUTION_${number}__`;
      index = end;
    } else outer += character;
  }
  return { outer, substitutions };
}

function insideDoubleQuotes(text: string): boolean {
  let inside = false;
  for (let index = 0; index < text.length; index++) {
    if (text[index] === "\\") index++;
    else if (text[index] === "'" && !inside) {
      const close = text.indexOf("'", index + 1);
      if (close === -1) return false;
      index = close;
    } else if (text[index] === '"') inside = !inside;
  }
  return inside;
}

function tokenize(outer: string): string[] {
  const tokens: string[] = [];
  let current = "";
  let quote: string | undefined;
  const flush = () => {
    if (current !== "") tokens.push(current);
    current = "";
  };
  for (let index = 0; index < outer.length; index++) {
    const character = outer[index] ?? "";
    if (quote !== undefined) {
      current += character;
      if (character === "\\" && quote === '"') current += outer[++index] ?? "";
      else if (character === quote) quote = undefined;
      continue;
    }
    if (character === "'" || character === '"') {
      quote = character;
      current += character;
    } else if (character === "#" && current === "") {
      const newline = outer.indexOf("\n", index);
      if (newline === -1) break;
      index = newline - 1;
    } else if (character === "\n") {
      flush();
      if (!continuingTokens.has(tokens.at(-1) ?? ";")) tokens.push(";");
    } else if (/\s/.test(character)) flush();
    else if (character === "\\") current += outer[++index] ?? "";
    else if (character === "&" && /^\d*>>?$/.test(current)) current += character;
    else if ("|&;()".includes(character)) {
      flush();
      const pair = outer.slice(index, index + 2);
      if (pair === "&&" || pair === "||") {
        tokens.push(pair);
        index++;
      } else tokens.push(character);
    } else current += character;
  }
  flush();
  return tokens;
}

/** Turns one logical line's tokens into events; one lexer per line. */
class ShellLineLexer {
  readonly events: ShellEvent[] = [];
  private words: string[] = [];
  private negated = false;
  private previous = ";";
  private header: "for" | "case" | "function" | undefined;
  private headerWords: string[] = [];
  private array: { prefix: string; elements: string[] } | undefined;
  private readonly tokens: readonly string[];
  private readonly line: number;
  private readonly substitutions: ReadonlyMap<number, ShellEvent[]>;
  private readonly inSubstitution: boolean;

  constructor(
    tokens: readonly string[],
    line: number,
    substitutions: ReadonlyMap<number, ShellEvent[]>,
    inSubstitution: boolean,
  ) {
    this.tokens = tokens;
    this.line = line;
    this.substitutions = substitutions;
    this.inSubstitution = inSubstitution;
  }

  run(): ShellEvent[] {
    for (let index = 0; index < this.tokens.length; index++) {
      const token = this.tokens[index] ?? "";
      if (this.array !== undefined) this.arrayElement(token);
      else if (operators.has(token)) this.close(token);
      else if (token === "(") index = this.openParenthesis(index);
      else if (token === ")") {
        this.close(")");
        this.events.push({ kind: "close-parenthesis", line: this.line });
      } else if (/^\d*>>?&?\d*$|^<$/.test(token)) {
        if (!/&\d+$/.test(token) && !token.endsWith("&")) index++;
      } else if (!/^\d*>>?/.test(token) && !token.startsWith("<")) index = this.word(token, index);
    }
    this.close("end");
    return this.events;
  }

  /** Emits a substitution's commands where its placeholder appears. */
  private emitSubstitutions(token: string): void {
    for (const match of token.matchAll(/__SUBSTITUTION_(\d+)__/g))
      for (const event of this.substitutions.get(Number(match[1])) ?? [])
        if (event.kind === "command") this.events.push(event);
  }

  private close(operator: string): void {
    const { line } = this;
    if (this.header === "for") {
      const variable = this.headerWords[0] ?? "";
      this.events.push({
        kind: "loop-header",
        line,
        variable: /^[A-Za-z_]\w*$/.test(variable) ? variable : "*",
        negated: this.negated,
      });
    } else if (this.header === "case")
      this.events.push({ kind: "case-header", line, negated: this.negated });
    else if (this.words.length > 0)
      this.events.push({
        kind: "command",
        command: {
          line,
          words: this.words,
          previous: this.previous,
          next: operator,
          negated: this.negated,
          inSubstitution: this.inSubstitution,
        },
      });
    this.previous = operator;
    this.words = [];
    this.negated = false;
    this.header = undefined;
    this.headerWords = [];
  }

  private arrayElement(token: string): void {
    this.emitSubstitutions(token);
    if (this.array === undefined) return;
    if (token === ")") {
      this.words.push(`${this.array.prefix}(${this.array.elements.join(" ")})`);
      this.array = undefined;
    } else if (token !== ";") this.array.elements.push(token);
  }

  /** An array assignment, a `name()` function definition, or a subshell. */
  private openParenthesis(index: number): number {
    const last = this.words.at(-1);
    if (
      this.header === undefined &&
      last !== undefined &&
      /^[A-Za-z_]\w*(\[[^\]]*\])?\+?=$/.test(last)
    ) {
      this.words.pop();
      this.array = { prefix: last, elements: [] };
      return index;
    }
    if (this.header === undefined && this.words.length === 1 && this.tokens[index + 1] === ")") {
      this.events.push({ kind: "function-definition", line: this.line, name: this.words[0] ?? "" });
      this.words = [];
      return index + 1;
    }
    const negated = this.negated && (this.words.length === 0 || this.isTimePrefix());
    this.close("(");
    this.events.push({ kind: "subshell-open", line: this.line, negated });
    return index;
  }

  /**
   * Whether the words so far are only `time` keywords, each with its `-p` / `--` options, after
   * which bash still accepts a pipeline's `!` (Review DR7: `time ! cargo build …`; DR8:
   * `time -p time -- ! cargo build …`).
   */
  private isTimePrefix(): boolean {
    if (this.words.length === 0) return false;
    let index = 0;
    while (index < this.words.length) {
      if (this.words[index] !== "time") return false;
      index++;
      while (index < this.words.length && this.words[index] === "-p") index++;
      if (this.words[index] === "--") index++;
    }
    return true;
  }

  /** A plain word: a reserved word or header at a command's start, else part of the command. */
  private word(token: string, index: number): number {
    this.emitSubstitutions(token);
    if (token === "!" && this.header === undefined && this.isTimePrefix()) {
      this.negated = true;
      return index;
    }
    if (this.words.length === 0 && this.header === undefined) {
      if ((reservedWords as readonly string[]).includes(token)) {
        this.events.push({
          kind: "reserved",
          line: this.line,
          word: token as ReservedWord,
          negated: this.negated,
        });
        this.negated = false;
        return index;
      }
      if (token === "!") {
        this.negated = true;
        return index;
      }
      // `exec` and `time` stay command words: `unwrapExecutionPrefixes` (shell-control-flow.ts)
      // follows them with their options (Review DR6).
      if (token === "for" || token === "select" || token === "case" || token === "function") {
        this.header = token === "select" ? "for" : token;
        return index;
      }
    }
    if (this.header === "function") {
      this.events.push({ kind: "function-definition", line: this.line, name: token });
      this.header = undefined;
      return this.tokens[index + 1] === "(" && this.tokens[index + 2] === ")" ? index + 2 : index;
    }
    if (this.header !== undefined) this.headerWords.push(token);
    else this.words.push(token);
    return index;
  }
}

/** Lexes one logical shell line into events, substitutions included where they occur. */
export function shellEvents(
  text: string,
  line: number,
  counter: SubstitutionCounter = { next: 0 },
  inSubstitution = false,
): ShellEvent[] {
  const { outer, substitutions } = extractSubstitutions(text, line, counter);
  return new ShellLineLexer(tokenize(outer), line, substitutions, inSubstitution).run();
}

/** Whether `text` ends inside a `$(…)`, an array `=(…)`, a quote, or after `&&`, `||`, `|`. */
function isOpen(text: string): boolean {
  let depth = 0;
  let quote: string | undefined;
  for (let index = 0; index < text.length; index++) {
    const character = text[index];
    if (quote === "'") {
      if (character === "'") quote = undefined;
      continue;
    }
    if (character === "\\") index++;
    else if (character === "'" && quote === undefined) quote = "'";
    else if (character === '"') quote = quote === '"' ? undefined : '"';
    else if (character === "#" && quote === undefined && /(^|\s)$/.test(text.slice(0, index)))
      return depth > 0;
    else if (
      quote === undefined &&
      character === "(" &&
      (text[index - 1] === "$" || text[index - 1] === "=" || depth > 0)
    )
      depth++;
    else if (quote === undefined && character === ")" && depth > 0) depth--;
  }
  if (depth > 0 || quote !== undefined) return true;
  return /(&&|\|\|?)\s*$/.test(text);
}

/**
 * Joins backslash continuations, lines inside an open `$(…)`, array or quote, and lines ending
 * in `&&`, `||` or `|`, keeping the first line's number.
 */
export function logicalLines(block: RunBlock): { line: number; text: string }[] {
  const logical: { line: number; text: string }[] = [];
  let pending: { line: number; text: string } | undefined;
  for (const entry of block.lines) {
    const backslash = /\\\s*$/.test(entry.text);
    const text = entry.text.replace(/\\\s*$/, " ");
    pending =
      pending === undefined
        ? { line: entry.line, text }
        : { ...pending, text: `${pending.text}${pending.text.endsWith(" ") ? "" : "\n"}${text}` };
    const continued = backslash || isOpen(pending.text);
    if (!continued) {
      logical.push(pending);
      pending = undefined;
    }
  }
  if (pending !== undefined) logical.push(pending);
  return logical;
}

/** Every event of one step's script, in order. */
export function stepEvents(block: RunBlock): ShellEvent[] {
  const counter: SubstitutionCounter = { next: 0 };
  return logicalLines(block).flatMap((entry) => shellEvents(entry.text, entry.line, counter));
}
