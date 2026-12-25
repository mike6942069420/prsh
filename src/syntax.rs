//! Source rewriting and shell parsing.
//!
//! `translate` turns prsh code into plain Python, keeping every line on the same line:
//! - `$word` / `$(...)` (and `$?word` / `$?(...)`) become
//!   `__prsh_sh__(mode, "shell text", slot, slot, ...)`
//! - `${NAME}` becomes `__prsh_env__["NAME"]`
//!
//! The shell text is parsed twice by the same parser (`Sc::shell`): once here, to find where
//! the block ends, report syntax errors early and extract the Python slots (`@name`, `@(expr)`,
//! nested `$...`), and once at run time by `parse`, which gets the slot values from Python in
//! the same order.

use std::cell::{Cell, OnceCell};
use std::ops::Range;

pub const RUN: u8 = 0; // statement on its own: output goes to the terminal
pub const CAPTURE: u8 = 1; // value is used: stdout is returned as a str
pub const BACKGROUND: u8 = 2; // ending with &: returns the job
pub const STATUS: u8 = 3; // `$?`: returns whether it succeeded
pub const STREAM: u8 = 4; // ending with |: returns its lines, as they come

#[derive(Debug)]
pub struct SynErr {
    pub msg: String,
    pub pos: usize,
    /// The input ended too early (unclosed quote or paren): the REPL asks for more lines.
    pub incomplete: bool,
}

#[derive(Debug, PartialEq)]
pub enum Part {
    /// Literal text, and whether it is quoted (no glob or `~` expansion).
    Lit(String, bool),
    /// Index of a value passed by Python.
    Slot(usize),
    Env(String),
}

#[derive(Debug)]
pub struct Word {
    pub parts: Vec<Part>,
    /// Where it is in the text.
    at: Range<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RedirKind {
    In,
    HereStr,
    Out,
    Append,
    Err,
    ErrAppend,
    ErrToOut,
}

/// How they are written, a longer one before those it starts with.
pub const REDIRECTIONS: [(&str, RedirKind); 7] = [
    ("2>&1", RedirKind::ErrToOut),
    ("2>>", RedirKind::ErrAppend),
    ("2>", RedirKind::Err),
    ("<<<", RedirKind::HereStr),
    ("<", RedirKind::In),
    (">>", RedirKind::Append),
    (">", RedirKind::Out),
];

#[derive(Debug, Default)]
pub struct Cmd {
    pub words: Vec<Word>,
    /// Each with its file, or an empty word for `2>&1`.
    pub redirs: Vec<(RedirKind, Word)>,
}

#[derive(Debug, Default)]
pub struct Pipeline {
    pub cmds: Vec<Cmd>,
    /// What it ends with: `&` (in the background), `|` (its output goes to Python, line by line)
    /// or nothing.
    pub ending: &'static str,
}

/// What a text ends in the middle of, for Tab.
#[derive(Debug, PartialEq)]
pub enum Cursor {
    /// A string, a comment, or what follows a syntax error: nothing to complete.
    Nothing,
    Python,
    /// The word that starts at `start`, or could: the last of `words`, its command's up to there,
    /// without their quotes. Or the `file` of a redirection, which isn't one of the command's.
    Word {
        start: usize,
        words: Vec<String>,
        file: bool,
    },
}

type Res<T> = Result<T, SynErr>;

/// Rewrites prsh source into Python source with the same number of lines.
pub fn translate(src: &str) -> Res<String> {
    let mut out = String::with_capacity(src.len() + 16);
    Sc::new(src).py(0, false, &mut out)?;
    Ok(out)
}

/// Parses the text of a shell block at run time.
pub fn parse(text: &str) -> Res<Pipeline> {
    Ok(Sc::new(text).shell(0, false)?.0)
}

/// What `text`, the input before the cursor, ends in the middle of.
pub fn cursor(text: &str) -> Cursor {
    let cell = OnceCell::new();
    let mut sc = Sc::new(text);
    sc.cursor = Some(&cell);
    let _ = sc.py(0, false, &mut String::new());
    cell.into_inner().unwrap_or(Cursor::Nothing)
}

/// The last word of a history entry that is one command (see `command`), as written, for Alt-.
pub fn last_word(entry: &str) -> Option<&str> {
    let (text, _) = command(entry.trim())?;
    let src = format!("($({text}))"); // as a value: alone, a final `|` is an error
    let sc = Sc::new(&src);
    sc.py(0, false, &mut String::new()).ok()?;
    let (start, end) = sc.last.get();
    text.get(start - 3..end - 3)
}

/// When `src` is one command, its shell text and where that starts: `$(` and `)` around anything,
/// or a `$` and no space after it outside brackets and quotes (`$ls`, `$ls.splitlines()`).
pub fn command(src: &str) -> Option<(&str, usize)> {
    if let Some(text) = src.strip_prefix("$(").and_then(|s| s.strip_suffix(')')) {
        return Some((text, 2));
    }
    let word = src
        .strip_prefix('$')
        .filter(|w| !w.is_empty() && !w.starts_with(['(', '{', '?']))?;
    let (mut depth, mut quote) = (0, 0);
    for c in word.bytes() {
        match c {
            _ if quote != 0 => quote = if c == quote { 0 } else { quote },
            b'\'' | b'"' => quote = c,
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b' ' | b'\t' if depth == 0 => return None,
            _ => {}
        }
    }
    Some((word, 1))
}

/// 1-based line and column of a byte position. The column counts characters, as Python's do.
pub fn line_col(src: &str, pos: usize) -> (usize, usize) {
    let before = &src[..pos.min(src.len())];
    let line = before.matches('\n').count() + 1;
    let col = before[before.rfind('\n').map_or(0, |i| i + 1)..]
        .chars()
        .count()
        + 1;
    (line, col)
}

fn is_ident_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_' || c >= 0x80
}

fn is_ident(c: u8) -> bool {
    is_ident_start(c) || c.is_ascii_digit()
}

/// Characters that end a shell word.
fn is_term(c: u8) -> bool {
    matches!(
        c,
        b' ' | b'\t' | b'\n' | b'|' | b'&' | b';' | b'<' | b'>' | b'(' | b')'
    )
}

/// Characters that end a `$word` written in Python code.
fn ends_py_word(c: u8) -> bool {
    is_term(c)
        || matches!(
            c,
            b'[' | b']' | b'{' | b'}' | b',' | b':' | b'\'' | b'"' | b'#'
        )
}

/// A Python string literal for `s`, on a single line.
fn py_str(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '\\' => o.push_str("\\\\"),
            '"' => o.push_str("\\\""),
            '\n' => o.push_str("\\n"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 || c == '\x7f' => o.push_str(&format!("\\x{:02x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// The Python call for a shell block. Newlines of the original text that are not already inside
/// the slot expressions are added before the closing paren, so line numbers stay the same.
fn sh_call(mode: u8, text: &str, slots: &[String]) -> String {
    let mut o = format!("__prsh_sh__({mode}, {}", py_str(text));
    let mut lines = text.matches('\n').count();
    for s in slots {
        o.push_str(", ");
        o.push_str(s);
        lines = lines.saturating_sub(s.matches('\n').count());
    }
    o.extend(std::iter::repeat_n('\n', lines));
    o.push(')');
    o
}

struct Sc<'a> {
    s: &'a str,
    b: &'a [u8],
    /// Where to note what the text ends in the middle of, when that is wanted.
    cursor: Option<&'a OnceCell<Cursor>>,
    /// Where the last word read is.
    last: Cell<(usize, usize)>,
}

impl<'a> Sc<'a> {
    fn new(s: &'a str) -> Self {
        Sc {
            s,
            b: s.as_bytes(),
            cursor: None,
            last: Cell::default(),
        }
    }

    /// Notes what the text ends in the middle of, if it ends at `i`. The innermost part of it does
    /// so first, and that one is kept.
    fn note(&self, i: usize, what: impl FnOnce() -> Cursor) {
        if let Some(cell) = self.cursor
            && self.eof(i)
        {
            cell.get_or_init(what);
        }
    }

    fn at(&self, i: usize) -> u8 {
        self.b.get(i).copied().unwrap_or(0)
    }

    fn eof(&self, i: usize) -> bool {
        i >= self.b.len()
    }

    fn err<T>(&self, msg: impl Into<String>, pos: usize, incomplete: bool) -> Res<T> {
        Err(SynErr {
            msg: msg.into(),
            pos,
            incomplete,
        })
    }

    /// The first position from `i` where `stop` is true, or the end.
    fn find(&self, i: usize, stop: impl Fn(usize) -> bool) -> usize {
        (i..self.b.len()).find(|&j| stop(j)).unwrap_or(self.b.len())
    }

    /// The end of the name at `i`.
    fn name(&self, i: usize) -> usize {
        self.find(i, |j| !is_ident(self.b[j]))
    }

    /// The end of the comment at `i`.
    fn comment(&self, i: usize) -> usize {
        let end = self.find(i, |j| self.b[j] == b'\n');
        self.note(end, || Cursor::Nothing);
        end
    }

    /// The character at `i`, or `""` at the end.
    fn char_at(&self, i: usize) -> &str {
        let len = self.s[i..].chars().next().map_or(0, char::len_utf8);
        &self.s[i..i + len]
    }

    // ---------------------------------------------------------------- Python level

    /// Copies Python code to `out`, rewriting `$` constructs. With `paren`, stops at the `)`
    /// closing an `@(` and returns its position. Otherwise runs to the end of the input.
    fn py(&self, mut i: usize, paren: bool, out: &mut String) -> Res<usize> {
        let start = i;
        let mut copied = i;
        let mut depth = 0usize;
        let mut stmt = !paren; // at the start of a statement
        let mut lambdas = 0; // whose parameters the next `:` ends, not a block's header
        loop {
            if self.eof(i) {
                self.note(i, || Cursor::Python);
                if paren {
                    return self.err("missing ) to close @(", start - 2, true);
                }
                out.push_str(&self.s[copied..]);
                return Ok(i);
            }
            match self.b[i] {
                b'#' => i = self.comment(i),
                b'\'' | b'"' => {
                    i = self.string(i, false)?;
                    stmt = false;
                }
                b'\\' if self.at(i + 1) == b'\n' => i += 2,
                b'\n' => {
                    i += 1;
                    if depth == 0 && !paren {
                        stmt = true;
                    }
                }
                b' ' | b'\t' | b'\x0c' => i += 1,
                b'(' | b'[' | b'{' => {
                    depth += 1;
                    i += 1;
                    stmt = false;
                }
                b')' | b']' | b'}' => {
                    if depth == 0 && paren && self.b[i] == b')' {
                        out.push_str(&self.s[copied..i]);
                        return Ok(i);
                    }
                    depth = depth.saturating_sub(1);
                    i += 1;
                    stmt = false;
                }
                b';' => {
                    i += 1;
                    stmt = true;
                }
                b':' => {
                    i += 1;
                    stmt = depth == 0 && !paren && self.at(i) != b'=' && lambdas == 0;
                    lambdas -= u32::from(depth == 0 && lambdas > 0);
                }
                b'$' => {
                    out.push_str(&self.s[copied..i]);
                    let (end, code) = self.dollar(i, stmt)?;
                    out.push_str(&code);
                    i = end;
                    copied = i;
                    stmt = false;
                }
                c if is_ident(c) => {
                    let end = self.name_or_string(i)?;
                    lambdas += u32::from(depth == 0 && &self.s[i..end] == "lambda");
                    i = end;
                    stmt = false;
                }
                _ => {
                    i += 1;
                    stmt = false;
                }
            }
        }
    }

    /// Skips a name, or an f-string or t-string, and returns the position after it.
    fn name_or_string(&self, i: usize) -> Res<usize> {
        let j = self.name(i);
        let is = |prefix: &&str| self.s[i..j].eq_ignore_ascii_case(prefix);
        let fstring =
            matches!(self.at(j), b'\'' | b'"') && ["f", "t", "fr", "rf", "tr", "rt"].iter().any(is);
        if fstring { self.string(j, true) } else { Ok(j) }
    }

    /// Skips a Python string literal starting at the quote `i` and returns the position after it.
    /// An unterminated one-line string is left for Python to report.
    fn string(&self, i: usize, fstring: bool) -> Res<usize> {
        let q = self.b[i];
        let triple = self.at(i + 1) == q && self.at(i + 2) == q;
        let mut j = if triple { i + 3 } else { i + 1 };
        loop {
            if self.eof(j) {
                self.note(j, || Cursor::Nothing);
                return if triple {
                    self.err("unterminated string", i, true)
                } else {
                    Ok(self.b.len()) // `j` is after it when it ends with `\`
                };
            }
            match self.b[j] {
                b'\\' if !fstring || self.at(j + 1) != b'{' => j += 2, // `\{` opens a field
                b'\n' if !triple => return Ok(j),
                c if c == q && (!triple || (self.at(j + 1) == q && self.at(j + 2) == q)) => {
                    return Ok(j + if triple { 3 } else { 1 });
                }
                b'{' if fstring && self.at(j + 1) == b'{' => j += 2,
                b'{' if fstring => j = self.fstring_field(j + 1)?,
                _ => j += 1,
            }
        }
    }

    /// Skips an f-string replacement field (after its `{`) and returns the position after its `}`.
    fn fstring_field(&self, mut j: usize) -> Res<usize> {
        let mut depth = 0usize;
        let mut format = false; // after its `:`: text, with fields of its own
        while !self.eof(j) {
            j = match self.b[j] {
                b'}' if depth == 0 => return Ok(j + 1),
                b'{' if format => self.fstring_field(j + 1)?,
                _ if format => j + 1,
                b'\'' | b'"' => self.string(j, false)?,
                b'#' => self.comment(j),
                c if is_ident_start(c) => self.name_or_string(j)?,
                c => {
                    match c {
                        b':' => format = depth == 0,
                        b'(' | b'[' | b'{' => depth += 1,
                        b')' | b']' | b'}' => depth = depth.saturating_sub(1),
                        _ => {}
                    }
                    j + 1
                }
            };
        }
        Ok(j)
    }

    /// A `$` in Python code. Returns the position after the construct and its Python code.
    fn dollar(&self, i: usize, stmt: bool) -> Res<(usize, String)> {
        let status = self.at(i + 1) == b'?';
        let d = i + 1 + usize::from(status); // after `$` or `$?`
        let (pipeline, slots, text, end) = match self.at(d) {
            b'(' => {
                let (p, slots, text_end, after) = self.shell(d + 1, true)?;
                (p, slots, &self.s[d + 1..text_end], after)
            }
            b'{' => return self.env(i),
            _ => {
                let end = self.find(d, |j| ends_py_word(self.b[j]) || self.method_call(j));
                let command = self.word_command(d, end); // a `$` alone too, for Tab
                if end == d {
                    let sigil = &self.s[i..d];
                    let msg = format!(
                        "expected a command after {sigil} (use {sigil}(...) when it has spaces)"
                    );
                    return self.err(msg, i, false);
                }
                let (p, slots) = command?;
                (p, slots, &self.s[d..end], end)
            }
        };
        // A statement on its own: nothing but spaces or a comment until the end of the statement.
        let k = self.find(end, |j| !matches!(self.b[j], b' ' | b'\t'));
        let alone = stmt && (self.eof(k) || matches!(self.b[k], b'\n' | b'#' | b';'));
        let mode = match pipeline.ending {
            "" if status => STATUS,
            "" if alone => RUN,
            "" => CAPTURE,
            ending if status => {
                let msg = format!("$? waits for the command: it can't end with {ending}");
                return self.err(&msg, i, false);
            }
            "&" => BACKGROUND,
            _ if alone => {
                let msg = "nothing reads its lines: use them, as in `for line in $(cmd |):`";
                return self.err(msg, i, false);
            }
            _ => STREAM,
        };
        Ok((end, sh_call(mode, text, &slots)))
    }

    /// Parses the text of a `$word`, from `start` to `end`.
    fn word_command(&self, start: usize, end: usize) -> Res<(Pipeline, Vec<String>)> {
        let mut sc = Sc::new(&self.s[..end]); // from the start: positions stay the same
        sc.cursor = self.cursor.filter(|_| self.eof(end));
        let (p, slots, ..) = sc.shell(start, false)?;
        Ok((p, slots))
    }

    /// `.name(` at `j`: a method call ends a `$word` (`$ls.splitlines()`), other dots belong
    /// to it (`$./run.sh`, `$python3.15`).
    fn method_call(&self, j: usize) -> bool {
        self.at(j) == b'.' && self.at(self.name(j + 1)) == b'('
    }

    /// `${NAME}` (Python or shell level). Returns the position after `}` and the Python code.
    fn env(&self, i: usize) -> Res<(usize, String)> {
        let name = self.env_name(i)?;
        Ok((
            i + 3 + name.len(),
            format!("__prsh_env__[{}]", py_str(name)),
        ))
    }

    fn env_name(&self, i: usize) -> Res<&'a str> {
        let j = self.name(i + 2);
        let name = &self.s[i + 2..j];
        let ok = !name.is_empty()
            && (name.bytes().all(|c| c.is_ascii_digit()) || !name.as_bytes()[0].is_ascii_digit());
        if self.at(j) != b'}' || !ok {
            return self.err("expected ${NAME}", i, false);
        }
        Ok(name)
    }

    // ---------------------------------------------------------------- shell level

    /// Parses a pipeline. With `paren`, stops at the unmatched `)`.
    /// Returns the pipeline, the Python code of its slots, the end of its text and the position
    /// after it (after the `)` when `paren`).
    fn shell(&self, start: usize, paren: bool) -> Res<(Pipeline, Vec<String>, usize, usize)> {
        let mut p = Pipeline::default();
        let mut cmd = Cmd::default();
        let mut slots = Vec::new();
        let mut i = start;
        let (text_end, after) = loop {
            i = self.skip_ws(i);
            if self.eof(i) {
                if p.ending.is_empty() {
                    self.word(i, &cmd, false, &mut slots)?; // an empty one, for Tab
                }
                if paren {
                    return self.err("missing ) to close $(", start - 2, true);
                }
                break (i, i);
            }
            if p.ending == "&" && self.b[i] != b')' {
                return self.err("& must be at the end of the command", i, false);
            }
            // Where a redirection starts, after its number (`2>`).
            let op = self.find(i, |j| !self.b[j].is_ascii_digit());
            match self.b[i] {
                b')' => break (i, i + 1),
                b'|' => {
                    if self.at(i + 1) == b'|' {
                        return self.err(
                            "|| is not supported: catch ShellError in Python instead",
                            i,
                            false,
                        );
                    }
                    if cmd.words.is_empty() {
                        return self.err("missing command before |", i, false);
                    }
                    p.cmds.push(std::mem::take(&mut cmd));
                    i += 1;
                }
                b';' => return self.err("; is not supported: use one $() per command", i, false),
                b'&' if self.at(i + 1) == b'&' => {
                    return self.err(
                        "&& is not supported: use one $() per command, a failure stops the rest",
                        i,
                        false,
                    );
                }
                b'&' => {
                    p.ending = "&";
                    i += 1;
                }
                b'(' => return self.err("unexpected ( (quote it)", i, false),
                _ if matches!(self.at(op), b'<' | b'>') => {
                    i = self.redirect(i, &mut cmd, &mut slots)?;
                }
                _ => {
                    let word = self.word(i, &cmd, false, &mut slots)?;
                    i = word.at.end;
                    cmd.words.push(word);
                }
            }
        };
        if !cmd.words.is_empty() {
            p.cmds.push(cmd);
        } else if p.cmds.is_empty() && cmd.redirs.is_empty() {
            return self.err("empty command", start, false);
        } else if p.ending.is_empty() && cmd.redirs.is_empty() {
            p.ending = "|"; // nothing after the last one
        } else {
            return self.err("missing command", text_end, false);
        }
        Ok((p, slots, text_end, after))
    }

    /// Skips spaces and comments.
    fn skip_ws(&self, mut i: usize) -> usize {
        loop {
            match self.at(i) {
                b' ' | b'\t' | b'\n' => i += 1,
                b'\\' if self.at(i + 1) == b'\n' => i += 2,
                b'#' => i = self.comment(i),
                _ => return i,
            }
        }
    }

    fn redirect(&self, mut i: usize, cmd: &mut Cmd, slots: &mut Vec<String>) -> Res<usize> {
        i += usize::from(self.s[i..].starts_with("1>")); // `1>` is `>`
        let rest = &self.s[i..];
        let Some(&(op, kind)) = REDIRECTIONS.iter().find(|(op, _)| rest.starts_with(op)) else {
            return self.err("only 1> and 2> can have a number", i, false);
        };
        const NO_DUP: &str = ">& is not supported (only 2>&1 is)";
        let j = i + op.len();
        let (start, file, missing) = match (kind, self.at(j)) {
            (RedirKind::In, b'<') => {
                let msg = "<< is not supported: use <<< with a Python string";
                return self.err(msg, i, false);
            }
            (RedirKind::ErrToOut, _) => {
                self.note(j, || Cursor::Nothing);
                (j, false, NO_DUP) // its word ends here: `2>&1x` isn't one
            }
            (_, b'&') => return self.err(NO_DUP, i, false),
            _ => (self.skip_ws(j), true, "missing file name after redirection"),
        };
        let word = self.word(start, cmd, file, slots)?;
        if word.parts.is_empty() == file {
            return self.err(missing, start, false);
        }
        let end = word.at.end;
        cmd.redirs.push((kind, word));
        Ok(end)
    }

    /// Parses the word that starts at `start`: one of `cmd`, or the `file` of a redirection.
    fn word(&self, start: usize, cmd: &Cmd, file: bool, slots: &mut Vec<String>) -> Res<Word> {
        let mut parts = Vec::new();
        let mut open = None; // where the quote that `i` is in starts
        let mut i = start;
        while !self.eof(i) && (open.is_some() || !is_term(self.b[i])) {
            let (next, quoted) = (self.at(i + 1), open.is_some());
            match self.b[i] {
                // The forms with brackets show where they end: they work anywhere, also quoted.
                // The others, only at the start of a word.
                b'@' if next == b'(' || i == start && is_ident_start(next) => {
                    i = self.slot(i, &mut parts, slots)?;
                }
                b'$' if matches!(next, b'(' | b'{') => i = self.sh_dollar(i, &mut parts, slots)?,
                b'$' if i == start && next == b'?' => {
                    return self.err("$? is only for Python code, as in `if $?(cmd):`", i, false);
                }
                b'$' if i == start && !self.eof(i + 1) && !is_term(next) => {
                    // `$word`: a nested command
                    let end = self.find(i + 1, |j| {
                        is_term(self.b[j]) || matches!(self.b[j], b'\'' | b'"')
                    });
                    let (_, nested) = self.word_command(i + 1, end)?;
                    slots.push(sh_call(CAPTURE, &self.s[i + 1..end], &nested));
                    parts.push(Part::Slot(slots.len() - 1));
                    i = end;
                }
                b'"' if !quoted && next == b'"' => {
                    add_text(&mut parts, "", true); // `""~` isn't the home directory
                    i += 2;
                }
                b'"' => {
                    open = if quoted { None } else { Some(i) };
                    i += 1;
                }
                b'\'' if !quoted => {
                    let end = self.find(i + 1, |j| self.b[j] == b'\'');
                    add_text(&mut parts, &self.s[i + 1..end], true);
                    open = self.eof(end).then_some(i);
                    i = end + usize::from(open.is_none());
                }
                b'\\' if next == b'\n' => i += 2,
                // In `"..."`, only before a character that is special there: else it is text.
                b'\\' if !quoted || matches!(next, b'"' | b'\\' | b'$' | b'@') => {
                    let c = self.char_at(i + 1);
                    add_text(&mut parts, c, true);
                    open = open.or(c.is_empty().then_some(i));
                    i += 1 + c.len();
                }
                _ => {
                    let c = self.char_at(i);
                    add_text(&mut parts, c, quoted);
                    i += c.len();
                }
            }
        }
        let word = Word {
            parts,
            at: start..i,
        };
        self.note(i, || {
            let words = cmd.words.iter().chain([&word]).map(|w| self.text(w));
            let words = words.collect();
            Cursor::Word { start, words, file }
        });
        if i > start {
            self.last.set((start, i));
        }
        match open.map(|q| (q, self.b[q])) {
            None => Ok(word),
            Some((q, b'\\')) => self.err("\\ at the end of the command", q, true),
            Some((q, c)) => self.err(format!("missing {} to close the quote", c as char), q, true),
        }
    }

    /// A word without its quotes, or as it is written when it has values.
    fn text(&self, word: &Word) -> String {
        let text = |part: &Part| match part {
            Part::Lit(text, _) => Some(text.clone()),
            _ => None,
        };
        let text: Option<String> = word.parts.iter().map(text).collect();
        text.unwrap_or_else(|| self.s[word.at.clone()].into())
    }

    /// `$(...)` or `${NAME}` inside a shell word.
    fn sh_dollar(&self, i: usize, parts: &mut Vec<Part>, slots: &mut Vec<String>) -> Res<usize> {
        if self.at(i + 1) == b'{' {
            let name = self.env_name(i)?;
            parts.push(Part::Env(name.to_string()));
            return Ok(i + 3 + name.len());
        }
        let (p, nested, text_end, after) = self.shell(i + 2, true)?;
        if !p.ending.is_empty() {
            let msg = format!("a command inside another can't end with {}", p.ending);
            return self.err(&msg, i, false);
        }
        slots.push(sh_call(CAPTURE, &self.s[i + 2..text_end], &nested));
        parts.push(Part::Slot(slots.len() - 1));
        Ok(after)
    }

    /// `@name` or `@(expr)`.
    fn slot(&self, i: usize, parts: &mut Vec<Part>, slots: &mut Vec<String>) -> Res<usize> {
        let end = if self.at(i + 1) == b'(' {
            let mut code = String::from("(");
            let close = self.py(i + 2, true, &mut code)?;
            code.push(')');
            slots.push(code);
            close + 1
        } else {
            let j = self.name(i + 1);
            slots.push(self.s[i + 1..j].to_string());
            j
        };
        parts.push(Part::Slot(slots.len() - 1));
        Ok(end)
    }
}

/// Adds literal text to a word, to its last part when that is of the same kind.
fn add_text(parts: &mut Vec<Part>, text: &str, quoted: bool) {
    match parts.last_mut() {
        Some(Part::Lit(last, q)) if *q == quoted => last.push_str(text),
        _ => parts.push(Part::Lit(text.into(), quoted)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tr(s: &str) -> String {
        translate(s).unwrap()
    }

    #[test]
    fn whole_commands() {
        for (src, text, start) in [
            ("$(ls -l)", "ls -l", 2),
            ("$()", "", 2),
            ("$(a) + $(b)", "a) + $(b", 2),
            ("$(for i in $()", "for i in $(", 2),
            ("$ls", "ls", 1),
            ("$ls.splitlines()", "ls.splitlines()", 1),
            ("$ls.split(' ')[0]", "ls.split(' ')[0]", 1),
            ("$ls.split(None, 1)", "ls.split(None, 1)", 1),
            ("$ls.split(') ')", "ls.split(') ')", 1),
        ] {
            assert_eq!(command(src), Some((text, start)), "{src}");
        }
        for src in [
            "",
            "ls",
            "$x + ${y}",
            "${HOME}",
            "$",
            "$ ls",
            "$(ls",
            " $(ls)",
            "$?(ls)",
            "$?ls",
            "$ls.split(')') + x",
        ] {
            assert_eq!(command(src), None, "{src}");
        }
    }

    #[test]
    fn python_is_untouched() {
        for s in [
            "x = 1\nprint(x)\n",
            "s = '$(ls)' + \"$x\" + '''$\n$'''  # $(ls)\n",
            "f = f\"{x['$a']} {y:>{w}}\"\n",
            "@decorator\ndef f(a, b): return a @ b\n",
        ] {
            assert_eq!(tr(s), s);
        }
    }

    /// A string ends where it does in Python: the `$a` in it is text, the `$x` after it a command.
    #[test]
    fn ends_of_strings() {
        for s in [
            r"'it\'s $a'",
            "'''a'b'$a''$a'''",
            "'{'",
            "1 if'{'in y else 0",
            "f'{{$a'",
            // A field of an f-string may have the same quotes (Python 3.12).
            r#"f"{"$a"}""#,
            r#"f"{"}"}$a""#,
            r#"f"{ {1: 2}["$a"] }""#,
            r#"f"{d[1:2] + "}$a"}""#,
            r#"f"{f'{"'"}'}""#,
            // Its format is text, with fields of its own. It may have comments.
            r#"f"{d:{'}"'}{d:'}}""#,
            "f'''{1 # (it's\n}'''",
            // A `\` before a `{` is only text.
            r#"f"\{"$a"}""#,
            r"rf'\{{'",
        ] {
            let expected = format!(r#"y = {s} + __prsh_sh__(1, "x")"#);
            assert_eq!(tr(&format!("y = {s} + $x")), expected);
        }
    }

    #[test]
    fn statement_or_value() {
        assert_eq!(tr("$(ls -l)"), r#"__prsh_sh__(0, "ls -l")"#);
        assert_eq!(
            tr("$htop  # comment"),
            r#"__prsh_sh__(0, "htop")  # comment"#
        );
        assert_eq!(tr("x = $(ls)"), r#"x = __prsh_sh__(1, "ls")"#);
        assert_eq!(tr("$(a\t\"\u{1}\")"), r#"__prsh_sh__(0, "a\t\"\x01\"")"#);
        assert_eq!(tr("if a: $make"), r#"if a: __prsh_sh__(0, "make")"#);
        // A lambda's `:` doesn't start a block: its body is a value.
        assert_eq!(tr("f = lambda: $ls"), r#"f = lambda: __prsh_sh__(1, "ls")"#);
        assert_eq!(
            tr("g = lambda x=d[1:2]: $ls"),
            r#"g = lambda x=d[1:2]: __prsh_sh__(1, "ls")"#
        );
        assert_eq!(
            tr("if lambda: 0: $make"),
            r#"if lambda: 0: __prsh_sh__(0, "make")"#
        );
        assert_eq!(
            tr("$make; $(./run)"),
            r#"__prsh_sh__(0, "make"); __prsh_sh__(0, "./run")"#
        );
        assert_eq!(
            tr("y = [$a, $b]"),
            r#"y = [__prsh_sh__(1, "a"), __prsh_sh__(1, "b")]"#
        );
        assert_eq!(tr("print($date)"), r#"print(__prsh_sh__(1, "date"))"#);
        // Alone on its line, but in a bracket.
        assert_eq!(tr("x = (\n$ls\n)"), "x = (\n__prsh_sh__(1, \"ls\")\n)");
        assert_eq!(
            tr("$ls.splitlines()"),
            r#"__prsh_sh__(1, "ls").splitlines()"#
        );
        assert_eq!(tr("$./run.sh"), r#"__prsh_sh__(0, "./run.sh")"#);
        assert_eq!(tr("$a.out.strip()"), r#"__prsh_sh__(1, "a.out").strip()"#);
        assert_eq!(tr("$(sleep 5 &)"), r#"__prsh_sh__(2, "sleep 5 &")"#);
        assert_eq!(tr("j = $(sleep 5 &)"), r#"j = __prsh_sh__(2, "sleep 5 &")"#);
        assert_eq!(parse("sleep 5 &  # why\n").unwrap().ending, "&");
    }

    #[test]
    fn success_as_a_bool() {
        // `$?` gives mode 3, as a statement or a value.
        assert_eq!(tr("$?(rm f)"), r#"__prsh_sh__(3, "rm f")"#);
        assert_eq!(
            tr("if $?(grep -q x @f):"),
            r#"if __prsh_sh__(3, "grep -q x @f", f):"#
        );
        assert_eq!(tr("ok = $?true"), r#"ok = __prsh_sh__(3, "true")"#);
        assert_eq!(tr("$?make.real"), r#"__prsh_sh__(3, "make.real")"#);
        // Inside a command, it's an error: bash's `$?` (the last status) has no meaning there.
        assert_eq!(
            tr("$(echo 'a$?' a$?b)"),
            r#"__prsh_sh__(0, "echo 'a$?' a$?b")"#
        );
        for src in [
            "$?(sleep 5 &)",
            "$?",
            "$? ls",
            "$?{HOME}",
            "$?()",
            "$(echo $?)",
            "$(a $?(b))",
        ] {
            assert!(translate(src).is_err(), "{src}");
        }
    }

    #[test]
    fn streams() {
        // A trailing `|` gives mode 4: its lines go to Python as they come.
        assert_eq!(
            tr("for l in $(ls |):"),
            r#"for l in __prsh_sh__(4, "ls |"):"#
        );
        assert_eq!(tr("x = $(a | b | )"), r#"x = __prsh_sh__(4, "a | b | ")"#);
        let p = parse("ls | grep x |  # why\n").unwrap();
        assert!(p.ending == "|" && p.cmds.len() == 2);
        assert_eq!(parse("ls | grep x").unwrap().ending, "");
        // Nothing would read it alone on its line, `$?` and `&` wait for it or don't, and a command
        // inside another gives a str.
        for src in [
            "$(ls |)",
            "$(ls |)  # c",
            "$(ls |); x = 1",
            "$?(ls |)",
            "x = $(echo $(ls |))",
            "x = $(ls | &)",
            "x = $(ls & |)",
            "x = $(|)",
            "x = $(ls | > f)",
        ] {
            assert!(translate(src).is_err(), "{src}");
        }
    }

    #[test]
    fn env_vars() {
        assert_eq!(tr("${HOME}"), r#"__prsh_env__["HOME"]"#);
        assert_eq!(tr("${PATH} += ':/x'"), r#"__prsh_env__["PATH"] += ':/x'"#);
        assert_eq!(tr("a = ${1}"), r#"a = __prsh_env__["1"]"#);
        assert!(translate("${1A}").is_err());
    }

    /// What Tab completes: the word before the cursor, with the command's words up to it.
    #[test]
    fn cursors() {
        let words: [(&str, &str, &[&str]); _] = [
            ("$ht", "ht", &["ht"]),
            ("$", "", &[""]),
            ("if $?gi", "gi", &["gi"]),
            ("x = $(gi", "gi", &["gi"]),
            ("if $?(gi", "gi", &["gi"]),
            ("$(git sta", "sta", &["git", "sta"]),
            ("$(git ", "", &["git", ""]),
            ("$(git\nsta", "sta", &["git", "sta"]),
            ("$(git \\\nsta", "sta", &["git", "sta"]),
            ("$(ls | gr", "gr", &["gr"]),
            ("$(ls | grep -", "-", &["grep", "-"]),
            ("$(ls $(which l", "l", &["which", "l"]),
            ("$(ls $whi", "whi", &["whi"]),
            ("$(a $(b c) d", "d", &["a", "$(b c)", "d"]),
            ("$(ls @na", "@na", &["ls", "@na"]),
            ("$(ls @(f(1)) sr", "sr", &["ls", "@(f(1))", "sr"]),
            ("$(ls @(x)y", "@(x)y", &["ls", "@(x)y"]),
            // A comment ends with its line. A `#` in a word starts none.
            ("if x:  # it's $(\n    $(git sta", "sta", &["git", "sta"]),
            ("$(git # it's\n sta", "sta", &["git", "sta"]),
            ("$(nix run x#y", "x#y", &["nix", "run", "x#y"]),
            // Without quotes. `\` is only text in a command's `'...'`.
            ("$(cat \"my fi", "\"my fi", &["cat", "my fi"]),
            ("$(cat \"a\\\"b c\" fi", "fi", &["cat", "a\"b c", "fi"]),
            ("$(cat 'a b' my\\ fi", "my\\ fi", &["cat", "a b", "my fi"]),
            ("$(cat my\\", "my\\", &["cat", "my"]),
            ("$(cut -d'\\' fi", "fi", &["cut", "-d\\", "fi"]),
            ("$(\\ls", "\\ls", &["ls"]),
            // Without redirections.
            ("$(git log 1>o ", "", &["git", "log", ""]),
            ("$(git log > o.txt --st", "--st", &["git", "log", "--st"]),
            ("$(git log 2>&1 --st", "--st", &["git", "log", "--st"]),
            ("$(git log <<< @x --st", "--st", &["git", "log", "--st"]),
            ("$(echo a2>o ", "", &["echo", "a2", ""]),
        ];
        let files: [(&str, &str, &[&str]); _] = [
            ("$(git log > ou", "ou", &["git", "log", "ou"]),
            ("$(git log >ou", "ou", &["git", "log", "ou"]),
            ("$(git log >> ", "", &["git", "log", ""]),
            ("$(git log 2> ", "", &["git", "log", ""]),
            ("$(echo 2 > o", "o", &["echo", "2", "o"]),
            ("$(> o", "o", &["o"]),
        ];
        for (list, file) in [(&words[..], false), (&files, true)] {
            for &(text, typed, words) in list {
                let start = text.len() - typed.len();
                let words = words.iter().map(|w| w.to_string()).collect();
                assert_eq!(cursor(text), Cursor::Word { start, words, file }, "{text}");
            }
        }
        for text in [
            "pri",
            ") + le",
            "$(ls) + le",
            "$(ls @(os.pa",
            "$(ls \"@(os.pa",
        ] {
            assert_eq!(cursor(text), Cursor::Python, "{text}");
        }
        // A string, a comment, after an error, and where only an operator can follow.
        for text in [
            "'$(ls",
            "'\\' $(ls",
            "'''\n$(ls",
            "f'{$(ls",
            "x  # $(ls",
            "$(git # sta",
            "$(ls; l",
            "$(ls && l",
            "$?{HO",
            "$(ls ${HO",
            "$(ls 2>&1",
            "$(sleep 5 &",
            "$(sleep 5 & ",
        ] {
            assert_eq!(cursor(text), Cursor::Nothing, "{text}");
        }
    }

    #[test]
    fn last_words() {
        let cases = [
            ("$(ls -la /etc)", Some("/etc")),
            ("$ls", Some("ls")),
            ("$(ls)", Some("ls")),
            ("  $(ls -la)  ", Some("-la")),
            ("$(cat 'my notes.txt')", Some("'my notes.txt'")),
            ("$(cp a my\\ file)", Some("my\\ file")),
            ("$(cat a\\ )", Some("a\\ ")),
            ("$(ls @(names))", Some("@(names)")),
            ("$(echo $(date))", Some("$(date)")),
            ("$(cat a | grep b)", Some("b")),
            ("$(ls); $(echo hi)", Some("hi")),
            ("$(sleep 5 &)", Some("5")),
            ("$(tail -f log |)", Some("log")),
            ("$(ls > out.txt)", Some("out.txt")),
            ("$(make all 2>&1)", Some("all")),
            ("$(make all 2>&1 | cat 2>&1 &)", Some("cat")),
            ("$(ls\n  -la)", Some("-la")),
            ("$(ls -la # all\n)", Some("-la")),
            ("$()", None),
            ("$( & )", None),
            ("x = 1", None),
            ("x = $(ls -la)", None),
            ("$ls.splitlines()", None),
            ("$(ls) + 'a'", None),
            ("for f in $(ls |):\n    print(f)", None),
        ];
        for (entry, word) in cases {
            assert_eq!(last_word(entry), word, "{entry:?}");
        }
    }

    #[test]
    fn slots_and_nesting() {
        assert_eq!(
            tr("$(rm @f @(g(1)))"),
            r#"__prsh_sh__(0, "rm @f @(g(1))", f, (g(1)))"#
        );
        assert_eq!(
            tr("$(vim $(which prsh))"),
            r#"__prsh_sh__(0, "vim $(which prsh)", __prsh_sh__(1, "which prsh"))"#
        );
        assert_eq!(
            tr("$(ls @($(cat f).split()))"),
            r#"__prsh_sh__(0, "ls @($(cat f).split())", (__prsh_sh__(1, "cat f").split()))"#
        );
        assert_eq!(
            tr("$(echo \"@(')')\")"),
            r#"__prsh_sh__(0, "echo \"@(')')\"", (')'))"#
        );
        // Inside a word, only the forms with brackets.
        assert_eq!(
            tr("$(cp a@(x)b$(c)d${E} me@x '@(y)' $f$g)"),
            r#"__prsh_sh__(0, "cp a@(x)b$(c)d${E} me@x '@(y)' $f$g", (x), __prsh_sh__(1, "c"), __prsh_sh__(1, "f$g"))"#
        );
    }

    #[test]
    fn lines_are_kept() {
        let out = tr("x = $(ls\n  -l\n  @(a +\n b) x@(\nc)y)\ny = 2");
        assert_eq!(out.matches('\n').count(), 5);
        assert!(out.ends_with("\ny = 2"));
    }

    #[test]
    fn error_columns_count_characters() {
        // `é` is two bytes: Python's columns, where `^` goes, count characters.
        assert_eq!(line_col("x\néé$(", 6), (2, 3));
    }

    #[test]
    fn errors() {
        // Where in the source, also in a `$word`, and whether the input only ends too early.
        for (src, pos, incomplete) in [
            ("$(ls; pwd)", 4, false),
            ("$(make && run)", 7, false),
            ("$(a || b)", 4, false),
            ("$ ls", 0, false),
            ("x = $$?", 5, false),
            ("$(echo $$?)", 8, false),
            ("x = $(ls", 4, true),
            ("$(echo 'x)", 7, true),
            ("$(echo \"x)", 7, true),
            ("$(echo x\\", 8, true),
            ("$(echo @(x", 7, true),
            ("$(ls 2>&1x)", 9, false),
            ("$(ls > # x\n)", 11, false),
            ("$()", 2, false),
            ("$( & )", 2, false),
            ("$(> f)", 5, false),
            ("$(ls | > f)", 10, false),
            ("x = $(ls | &)", 12, false),
            ("x = '''", 4, true),
        ] {
            let e = translate(src).unwrap_err();
            assert_eq!((e.pos, e.incomplete), (pos, incomplete), "{src}");
        }
        // Left for Python to report.
        for s in [
            "x = 'a",
            "x = 'a\\",
            "f'\\",
            "f'{'\\",
            "rb\"\\",
            "x = 'a\ny = 'b$c'",
            "x = \\é",
        ] {
            assert_eq!(tr(s), s);
        }
    }

    #[test]
    fn pipeline_structure() {
        let p = parse("ls ~/*.rs | grep -v x > out 2>&1").unwrap();
        assert_eq!(p.cmds.len(), 2);
        let word = &p.cmds[0].words[1];
        assert_eq!(word.parts, [Part::Lit("~/*.rs".into(), false)]);
        assert_eq!(p.cmds[1].redirs.len(), 2);
        assert_eq!(p.cmds[1].redirs[1].0, RedirKind::ErrToOut);
        let p = parse("echo \"a ${HOME} @(x) @y\" 'b' c\\ d nix#x # comment").unwrap();
        let w = &p.cmds[0].words;
        assert_eq!(w.len(), 5);
        assert_eq!(
            w[1].parts,
            [
                Part::Lit("a ".into(), true),
                Part::Env("HOME".into()),
                Part::Lit(" ".into(), true),
                Part::Slot(0),
                Part::Lit(" @y".into(), true) // in quotes, only `@(...)` inserts
            ]
        );
        assert_eq!(
            w[3].parts,
            [
                Part::Lit("c".into(), false),
                Part::Lit(" ".into(), true),
                Part::Lit("d".into(), false)
            ]
        );
        assert_eq!(w[4].parts, [Part::Lit("nix#x".into(), false)]);
        let p = parse("a${B}c@(x)\"d${E}\"").unwrap();
        assert_eq!(
            p.cmds[0].words[0].parts,
            [
                Part::Lit("a".into(), false),
                Part::Env("B".into()),
                Part::Lit("c".into(), false),
                Part::Slot(0),
                Part::Lit("d".into(), true),
                Part::Env("E".into())
            ]
        );
    }

    /// Every short text of what means something here, alone, in a command and in an f-string:
    /// nothing panics, each line stays in its place, a text without `$` stays as it is, an error is
    /// somewhere in the text, and a command is read the same again when it runs. The word that Tab
    /// completes is the one that the next letter typed goes on with.
    #[test]
    fn every_short_text() {
        let pieces = [
            "", "$", "(", ")", "{", "}", "@", "'", "\"", "\\", "\n", " ", "#", "|", "&", ">", "2",
            "f", "é",
        ];
        let check = |text: &str| {
            for (before, after) in [("", ""), ("$(", ")"), ("f\"{", "}\"")] {
                let src = &format!("{before}{text}{after}");
                let lines = |s: &str| s.matches('\n').count();
                let ok = match std::panic::catch_unwind(|| translate(src)).expect(src) {
                    Ok(out) => lines(&out) == lines(src) && (out == *src || src.contains('$')),
                    Err(e) => src.is_char_boundary(e.pos) && (e.incomplete || src.contains('$')),
                };
                assert!(ok, "{src:?}");
            }
            let src = &format!("$({text})");
            std::panic::catch_unwind(|| last_word(src).map(str::len)).expect(src);
            if let Ok((first, slots, end, _)) = Sc::new(src).shell(2, true) {
                let again = format!("  {}", &src[2..end]); // each word in the same place
                let again = format!("{:?}", parse(&again).expect(src));
                assert_eq!(again, format!("{first:?}"), "{src:?}");
                assert_eq!(again.matches("Slot(").count(), slots.len(), "{src:?}");
            }
            for typed in [text.to_string(), format!("$({text}")] {
                let at = std::panic::catch_unwind(|| cursor(&typed)).expect(&typed);
                // Not for a `$`: it is text in a command, but `$z` is a command.
                if let Cursor::Word {
                    start,
                    mut words,
                    file,
                } = at
                    && typed[start..] != *"$"
                {
                    words.last_mut().unwrap().push('z');
                    let more = cursor(&format!("{typed}z"));
                    assert_eq!(more, Cursor::Word { start, words, file }, "{typed:?}");
                }
            }
        };
        std::thread::scope(|s| {
            for first in pieces {
                s.spawn(move || {
                    for i in 0..pieces.len().pow(4) {
                        let piece = |n| pieces[i / pieces.len().pow(n) % pieces.len()];
                        check(&(0..4).fold(first.to_string(), |text, n| text + piece(n)));
                    }
                });
            }
        });
    }

    /// Python's own library has no commands: every file of it stays as it is.
    #[test]
    fn python_library_is_untouched() {
        let list = "import glob, os\nfor f in glob.glob(os.__file__[:-5] + '**/*.py', recursive=True): print(f)";
        let mut python = std::process::Command::new("python3");
        let files = python.args(["-c", list]).output().unwrap().stdout;
        assert!(!files.is_empty());
        for file in String::from_utf8(files).unwrap().lines() {
            let src = std::fs::read_to_string(file).unwrap();
            assert!(translate(&src).is_ok_and(|t| t == src), "{file}");
        }
    }
}
