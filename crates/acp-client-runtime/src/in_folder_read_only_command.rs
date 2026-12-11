//! Reads a shell command line made only of read-only programs, for the
//! in-folder rule (D1 R18 read side): `cat`, `ls`, `head`, `tail`, `wc`,
//! `stat`, `file`, `du`, `cmp`, `grep` (`egrep`, `fgrep`), `rg` and `cd`,
//! joined by `&&`, optionally sent to the background by one trailing `&`.
//!
//! Words may be quoted: single-quoted text is literal; double-quoted text
//! may not hold `$`, a backtick, a backslash or `!`. Unquoted text may not
//! hold any other shell syntax (expansions, globs, redirections, pipes,
//! subshells, separators, braces, `~`, `=`, comments). Each program takes
//! only its own listed options; a search pattern is data. Every `cd` target
//! must be absolute (a relative one may go through `CDPATH`, `-` goes to
//! `OLDPWD`). A relative operand is joined onto the folder the last `cd` in
//! the line moved to; before any `cd` the folder the command runs in is
//! unknown, so it is unreadable. Anything else is not a read-only line, and
//! the strict single-utility rule decides it.

use std::path::{Path, PathBuf};

/// One read-only program: its value-less options, the options that take a
/// number or a datum as the next word, and how its operands read.
struct ReadOnlyProgram {
    names: &'static [&'static str],
    /// Whole option words it takes without a value.
    flags: &'static [&'static str],
    /// Option letters that may be clustered after one `-` (`-rn`).
    cluster_letters: &'static str,
    /// Options whose next word is a count.
    count_options: &'static [&'static str],
    /// Options whose next word is data: a pattern, glob or type name.
    data_options: &'static [&'static str],
    /// Value-less options that put it in a mode with no search pattern, so
    /// its first operand is a path too (`rg --files <dir>`).
    no_pattern_flags: &'static [&'static str],
    /// Its first operand is a search pattern unless `-e` or a no-pattern
    /// option said otherwise.
    pattern_operand: bool,
    /// With no path operand it reads the folder it runs in.
    reads_folder_by_default: bool,
    /// It takes `-<count>` (`head -20`).
    takes_bare_count: bool,
}

const PROGRAMS: &[ReadOnlyProgram] = &[
    ReadOnlyProgram {
        names: &["cat"],
        flags: &["-n", "-b", "-s"],
        cluster_letters: "",
        count_options: &[],
        data_options: &[],
        no_pattern_flags: &[],
        pattern_operand: false,
        reads_folder_by_default: false,
        takes_bare_count: false,
    },
    ReadOnlyProgram {
        names: &["ls"],
        flags: &[],
        cluster_letters: "laAh1dF",
        count_options: &[],
        data_options: &[],
        no_pattern_flags: &[],
        pattern_operand: false,
        reads_folder_by_default: true,
        takes_bare_count: false,
    },
    ReadOnlyProgram {
        names: &["head", "tail"],
        flags: &[],
        cluster_letters: "",
        count_options: &["-n", "-c"],
        data_options: &[],
        no_pattern_flags: &[],
        pattern_operand: false,
        reads_folder_by_default: false,
        takes_bare_count: true,
    },
    ReadOnlyProgram {
        names: &["wc"],
        flags: &[],
        cluster_letters: "lwcm",
        count_options: &[],
        data_options: &[],
        no_pattern_flags: &[],
        pattern_operand: false,
        reads_folder_by_default: false,
        takes_bare_count: false,
    },
    ReadOnlyProgram {
        names: &["stat", "file"],
        flags: &[],
        cluster_letters: "",
        count_options: &[],
        data_options: &[],
        no_pattern_flags: &[],
        pattern_operand: false,
        reads_folder_by_default: false,
        takes_bare_count: false,
    },
    ReadOnlyProgram {
        names: &["du"],
        flags: &[],
        cluster_letters: "shk",
        count_options: &[],
        data_options: &[],
        no_pattern_flags: &[],
        pattern_operand: false,
        reads_folder_by_default: true,
        takes_bare_count: false,
    },
    ReadOnlyProgram {
        names: &["cmp"],
        flags: &[],
        cluster_letters: "sl",
        count_options: &[],
        data_options: &[],
        no_pattern_flags: &[],
        pattern_operand: false,
        reads_folder_by_default: false,
        takes_bare_count: false,
    },
    // `-R` (follow every symlink on BSD), `-f` (patterns from a file) and
    // `--include`-style long options are left out: each asks.
    ReadOnlyProgram {
        names: &["grep", "egrep", "fgrep"],
        flags: &[],
        cluster_letters: "vEFilnrcwxhHoqs",
        count_options: &["-A", "-B", "-C", "-m"],
        data_options: &["-e"],
        no_pattern_flags: &[],
        pattern_operand: true,
        reads_folder_by_default: false,
        takes_bare_count: false,
    },
    // `-L` (follow symlinks) and `--pre` (runs a program) are left out.
    ReadOnlyProgram {
        names: &["rg"],
        flags: &[],
        cluster_letters: "inlFwcSvoHN",
        count_options: &["-A", "-B", "-C", "-m"],
        data_options: &["-e", "-g", "-t"],
        // `--files` lists files without searching: every operand is a path.
        no_pattern_flags: &["--files"],
        pattern_operand: true,
        reads_folder_by_default: true,
        takes_bare_count: false,
    },
];

/// Characters never allowed outside quotes in a read-only line.
const UNQUOTED_SYNTAX: &[char] = &[
    '$', '`', '|', ';', '<', '>', '(', ')', '{', '}', '*', '?', '[', ']', '~', '\\', '#', '!', '=',
    '\n', '\r',
];
/// Characters never allowed inside double quotes in a read-only line.
const DOUBLE_QUOTED_SYNTAX: &[char] = &['$', '`', '\\', '!', '\n', '\r'];

#[derive(Debug, PartialEq, Eq)]
enum Token {
    Word(String),
    And,
    Background,
}

/// Every path a read-only line names, absolute but not yet resolved:
/// `None` when the line is not a read-only line, or names a path it can't
/// place for certain.
pub(crate) fn read_only_command_paths(command: &str) -> Option<Vec<PathBuf>> {
    let tokens = tokens(command)?;
    let mut items: Vec<Vec<String>> = vec![Vec::new()];
    let mut background = false;
    for token in tokens {
        if background {
            return None;
        }
        match token {
            Token::Word(word) => items.last_mut()?.push(word),
            Token::And => items.push(Vec::new()),
            Token::Background => background = true,
        }
    }
    let mut folder: Option<PathBuf> = None;
    let mut paths = Vec::new();
    for words in items {
        let (program, args) = words.split_first()?;
        if program == "cd" {
            // Only an absolute target lands where it says: a relative one may
            // go through `CDPATH`, and `-` goes to `OLDPWD`, neither of which
            // this line shows.
            let [target] = args else {
                return None;
            };
            let moved_to = Path::new(target);
            if !moved_to.is_absolute() {
                return None;
            }
            paths.push(moved_to.to_path_buf());
            folder = Some(moved_to.to_path_buf());
            continue;
        }
        let grammar = PROGRAMS
            .iter()
            .find(|candidate| candidate.names.contains(&program.as_str()))?;
        let operands = operands(grammar, args)?;
        if operands.is_empty() {
            if !grammar.reads_folder_by_default && !reads_recursively(grammar, args) {
                continue;
            }
            paths.push(folder.clone()?);
        }
        for operand in operands {
            paths.push(place(operand, folder.as_deref())?);
        }
    }
    (!paths.is_empty()).then_some(paths)
}

/// `grep -r` with no path searches the folder it runs in.
fn reads_recursively(grammar: &ReadOnlyProgram, args: &[String]) -> bool {
    grammar.names.contains(&"grep")
        && args
            .iter()
            .take_while(|word| *word != "--")
            .any(|word| word.starts_with('-') && !word.starts_with("--") && word.contains('r'))
}

/// An operand as an absolute path: as written when absolute, else joined to
/// the folder a `cd` moved to.
fn place(operand: &str, folder: Option<&Path>) -> Option<PathBuf> {
    let path = Path::new(operand);
    if operand.is_empty() {
        return None;
    }
    if path.is_absolute() {
        return Some(path.to_path_buf());
    }
    folder.map(|folder| folder.join(path))
}

/// The path operands of one program's words; `None` for an option it
/// doesn't take.
fn operands<'a>(grammar: &ReadOnlyProgram, args: &'a [String]) -> Option<Vec<&'a str>> {
    let mut operands = Vec::new();
    let mut pattern_given = false;
    let mut options_ended = false;
    let mut words = args.iter();
    while let Some(word) = words.next() {
        let text = word.as_str();
        let Some(letters) = text
            .strip_prefix('-')
            .filter(|_| !options_ended && text != "-")
        else {
            operands.push(text);
            continue;
        };
        if text == "--" {
            options_ended = true;
        } else if grammar.no_pattern_flags.contains(&text) {
            pattern_given = true;
        } else if grammar.flags.contains(&text) {
        } else if grammar.count_options.contains(&text) {
            let count = words.next()?;
            if count.is_empty() || !count.chars().all(|digit| digit.is_ascii_digit()) {
                return None;
            }
        } else if grammar.data_options.contains(&text) {
            words.next()?;
            pattern_given |= text == "-e";
        } else if grammar.takes_bare_count && letters.chars().all(|digit| digit.is_ascii_digit()) {
        } else if text.starts_with("--")
            || grammar.cluster_letters.is_empty()
            || !letters
                .chars()
                .all(|letter| grammar.cluster_letters.contains(letter))
        {
            return None;
        }
    }
    if grammar.pattern_operand && !pattern_given {
        if operands.is_empty() {
            return None;
        }
        operands.remove(0);
    }
    Some(operands)
}

/// Splits a line into words, `&&` and a trailing `&`; `None` for any other
/// shell syntax.
fn tokens(command: &str) -> Option<Vec<Token>> {
    let mut tokens = Vec::new();
    let mut word: Option<String> = None;
    let mut characters = command.chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            ' ' | '\t' => {
                if let Some(done) = word.take() {
                    tokens.push(Token::Word(done));
                }
            }
            '\'' => {
                let text = word.get_or_insert_with(String::new);
                loop {
                    match characters.next()? {
                        '\'' => break,
                        '\n' | '\r' => return None,
                        quoted => text.push(quoted),
                    }
                }
            }
            '"' => {
                let text = word.get_or_insert_with(String::new);
                loop {
                    match characters.next()? {
                        '"' => break,
                        quoted if DOUBLE_QUOTED_SYNTAX.contains(&quoted) => return None,
                        quoted => text.push(quoted),
                    }
                }
            }
            '&' => {
                if let Some(done) = word.take() {
                    tokens.push(Token::Word(done));
                }
                if characters.peek() == Some(&'&') {
                    characters.next();
                    tokens.push(Token::And);
                } else {
                    tokens.push(Token::Background);
                }
            }
            unquoted if UNQUOTED_SYNTAX.contains(&unquoted) => return None,
            unquoted => word.get_or_insert_with(String::new).push(unquoted),
        }
    }
    if let Some(done) = word.take() {
        tokens.push(Token::Word(done));
    }
    Some(tokens)
}

#[cfg(test)]
#[path = "in_folder_read_only_command_test.rs"]
mod tests;
