//! Source rewriting and shell parsing.
//!
//! `translate` turns prsh code into plain Python, keeping every line on the same line:
//! - a command (`$name`, `$(cmd)`, or `$ cmd` to the end of the line, and the same after a sign, as
//!   in `$?name`) becomes `__prsh_sh__(sign, "shell text", slot, slot, ...)`
//! - `${NAME}` becomes `__prsh_env__["NAME"]`
//!
//! The shell text is parsed twice by the same parser (`Sc::shell`): once here, to find where
//! the block ends, report syntax errors early and extract the Python slots (`@name`, `@(expr)`,
//! nested `$...`), and once at run time by `parse`, which gets the slot values from Python in
//! the same order.

use std::cell::{Cell, OnceCell};
use std::ops::Range;
use unicode_ident::{is_xid_continue, is_xid_start};

/// What may follow a `$`, to say what Python gets from the command (see `run::sh`). None of them
/// may start a name or a path: `$n` would make `$nix` ambiguous, and `$/` a mistyped path.
pub const SIGNS: &[u8] = b"*?!|&";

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

/// What other shells have, and what to write instead. A longer one is before those it starts with.
const UNSUPPORTED: [(&str, &str); 10] = [
    (
        "||",
        "|| is not supported: test the command with $? in Python instead",
    ),
    (
        "&&",
        "&& is not supported: write one command per line, a failure stops the rest",
    ),
    ("&>", "&> is not supported: write > file 2>&1"),
    ("<(", "<(...) is not supported: write to a file first"),
    (">(", ">(...) is not supported: write to a file first"),
    ("`", "`...` is not supported: write $(...)"),
    ("&", "to run it in the background, start it with $&"),
    (";", "; is not supported: write one command per line"),
    ("(", "unexpected ( (quote it)"),
    (
        ")",
        "unexpected ) (quote it, or write the command in $(...) when more follows)",
    ),
];

#[derive(Debug, Default)]
pub struct Cmd {
    pub words: Vec<Word>,
    /// Each with its file, or an empty word for `2>&1`.
    pub redirs: Vec<(RedirKind, Word)>,
}

/// What a text ends in the middle of, for Tab.
#[derive(Debug, PartialEq)]
pub enum Cursor {
    /// A string, a comment, or what follows a syntax error: nothing to complete.
    Nothing,
    Python,
    /// `@name` in a command.
    Name,
    /// `$name`, which starts there. After it comes Python, or the rest of a word.
    Command(usize),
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
pub fn parse(text: &str) -> Res<Vec<Cmd>> {
    Ok(Sc::new(text).shell(0, None)?.0)
}

/// What `text`, the input before the cursor, ends in the middle of.
pub fn cursor(text: &str) -> Cursor {
    let cell = OnceCell::new();
    let mut sc = Sc::new(text);
    sc.cursor = Some(&cell);
    let _ = sc.py(0, false, &mut String::new());
    cell.into_inner().unwrap_or(Cursor::Nothing)
}

/// The last word of the last command in `code` (up to an error), as written, for Alt-.
pub fn last_word(code: &str) -> Option<&str> {
    let sc = Sc::new(code);
    let _ = sc.py(0, false, &mut String::new());
    let (start, end) = sc.last.get();
    (start < end).then(|| &code[start..end])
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

fn starts_name(c: char) -> bool {
    c == '_' || is_xid_start(c)
}

/// Whether it is a Python name, which is what a `$` or a `@` takes without brackets.
pub fn is_name(text: &str) -> bool {
    text.starts_with(starts_name) && text.chars().all(is_xid_continue)
}

/// Characters that end a shell word.
fn is_term(c: u8) -> bool {
    matches!(
        c,
        b' ' | b'\t' | b'\n' | b'|' | b'&' | b';' | b'<' | b'>' | b'(' | b')' | b'`'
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
fn sh_call(sign: &str, text: &str, slots: &[String]) -> String {
    let mut o = format!("__prsh_sh__(\"{sign}\", {}", py_str(text));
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
        let len = self.s[i..].find(|c| !is_xid_continue(c));
        len.map_or(self.b.len(), |len| i + len)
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
                _ => {
                    let end = self.name_or_string(i)?;
                    lambdas += u32::from(depth == 0 && &self.s[i..end] == "lambda");
                    i = end;
                    stmt = false;
                }
            }
        }
    }

    /// Skips a name, an f-string, a t-string or one character. Returns the position after it.
    fn name_or_string(&self, i: usize) -> Res<usize> {
        let j = self.name(i).max(i + self.char_at(i).len());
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
                c => {
                    match c {
                        b':' => format = depth == 0,
                        b'(' | b'[' | b'{' => depth += 1,
                        b')' | b']' | b'}' => depth = depth.saturating_sub(1),
                        _ => {}
                    }
                    self.name_or_string(j)?
                }
            };
        }
        Ok(j)
    }

    /// A `$` in Python code or in a command. Returns the position after it and its Python code.
    fn dollar(&self, i: usize, stmt: bool) -> Res<(usize, String)> {
        if self.at(i + 1) == b'{' {
            return self.env(i, ['[', ']']);
        }
        let d = i + 1 + usize::from(SIGNS.contains(&self.at(i + 1)));
        let sign = &self.s[i + 1..d];
        // The command is a name, in brackets, or the rest of the line.
        let (text, after, slots) = match self.at(d) {
            c @ (b'(' | b' ') => {
                let close = if c == b'(' { b')' } else { b'\n' };
                let (cmds, slots, end) = self.shell(d + 1, Some(close))?;
                if cmds.is_empty() {
                    // Nothing, or only a comment: as an empty line.
                    if stmt && sign.is_empty() && c == b' ' {
                        return Ok((d, "pass".into()));
                    }
                    return self.err("empty command", d + 1, false);
                }
                (d + 1..end, end + usize::from(c == b'('), slots)
            }
            _ => {
                let end = self.name(d);
                self.note(end, || Cursor::Command(d));
                if !is_name(&self.s[d..end]) {
                    let msg = format!("expected a name, a ( or a space after ${sign}");
                    return self.err(msg, d, false);
                }
                self.last.set((d, end));
                (d..end, end, Vec::new())
            }
        };
        // Alone (then only spaces or a comment until the end of the statement), it gives Python
        // nothing: its output goes to the terminal.
        let k = self.find(after, |j| !matches!(self.b[j], b' ' | b'\t'));
        let alone = stmt && (self.eof(k) || matches!(self.b[k], b'\n' | b'#' | b';'));
        let sign = match sign {
            "" | "|" if alone => "",
            "" => "$",
            _ => sign,
        };
        Ok((after, sh_call(sign, &self.s[text], &slots)))
    }

    /// `${NAME}`. Returns the position after it and its Python code: `__prsh_env__` and the name,
    /// between the brackets given.
    fn env(&self, i: usize, [open, close]: [char; 2]) -> Res<(usize, String)> {
        let j = self.name(i + 2);
        let name = &self.s[i + 2..j];
        let number = !name.is_empty() && name.bytes().all(|c| c.is_ascii_digit()); // `${1}`
        if self.at(j) != b'}' || !number && !is_name(name) {
            return self.err("expected ${NAME}", i, false);
        }
        Ok((j + 1, format!("__prsh_env__{open}\"{name}\"{close}")))
    }

    // ---------------------------------------------------------------- shell level

    /// Parses a pipeline, up to `end`: the `)` that closes its bracket, the `\n` that ends its
    /// line, or `None`, the end of the text. Returns its commands, the Python code of its slots and
    /// where it ends.
    fn shell(&self, start: usize, end: Option<u8>) -> Res<(Vec<Cmd>, Vec<String>, usize)> {
        let (mut cmds, mut slots) = (Vec::new(), Vec::new());
        let mut cmd = Cmd::default();
        let mut i = start;
        loop {
            i = self.skip_ws(i, end);
            if self.eof(i) {
                self.word(i, &cmd, false, &mut slots)?; // an empty one, for Tab
                if end == Some(b')') {
                    return self.err("missing ) to close (", start - 1, true);
                }
                break;
            }
            if Some(self.b[i]) == end {
                break;
            }
            let rest = &self.s[i..];
            if let Some((_, msg)) = UNSUPPORTED.iter().find(|(op, _)| rest.starts_with(op)) {
                return self.err(*msg, i, false);
            }
            // Where a redirection starts, after its number (`2>`).
            let op = self.find(i, |j| !self.b[j].is_ascii_digit());
            if self.b[i] == b'|' {
                if cmd.words.is_empty() {
                    return self.err("missing command before |", i, false);
                }
                cmds.push(std::mem::take(&mut cmd));
                i = self.skip_ws(i + 1, None); // it goes on, on the next line too
            } else if matches!(self.at(op), b'<' | b'>') {
                i = self.redirect(i, end, &mut cmd, &mut slots)?;
            } else {
                let word = self.word(i, &cmd, false, &mut slots)?;
                i = word.at.end;
                cmd.words.push(word);
            }
        }
        if !cmd.words.is_empty() {
            cmds.push(cmd);
            return Ok((cmds, slots, i));
        }
        match (cmds.is_empty(), cmd.redirs.is_empty()) {
            (true, true) => Ok((cmds, slots, i)),
            (_, false) => self.err("missing command", i, false),
            _ => {
                let msg = "missing command after | (for its lines as they come, start it with $|)";
                self.err(msg, i, self.eof(i))
            }
        }
    }

    /// Skips spaces and comments, and new lines unless one is the `end`.
    fn skip_ws(&self, mut i: usize, end: Option<u8>) -> usize {
        loop {
            match self.at(i) {
                b'\n' if end == Some(b'\n') => return i,
                b' ' | b'\t' | b'\n' => i += 1,
                b'\\' if self.at(i + 1) == b'\n' => i += 2,
                b'#' => i = self.comment(i),
                _ => return i,
            }
        }
    }

    fn redirect(
        &self,
        mut i: usize,
        end: Option<u8>,
        cmd: &mut Cmd,
        slots: &mut Vec<String>,
    ) -> Res<usize> {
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
            _ => (
                self.skip_ws(j, end),
                true,
                "missing file name after redirection",
            ),
        };
        let word = self.word(start, cmd, file, slots)?;
        if word.parts.is_empty() == file {
            return self.err(missing, start, false);
        }
        let after = word.at.end;
        cmd.redirs.push((kind, word));
        Ok(after)
    }

    /// Parses the word that starts at `start`: one of `cmd`, or the `file` of a redirection.
    fn word(&self, start: usize, cmd: &Cmd, file: bool, slots: &mut Vec<String>) -> Res<Word> {
        let mut parts = Vec::new();
        let mut open = None; // where the quote that `i` is in starts
        let mut i = start;
        while !self.eof(i) && (open.is_some() || !is_term(self.b[i])) {
            let (next, quoted) = (self.at(i + 1), open.is_some());
            match self.b[i] {
                b'$' if !quoted && next == b'\'' => {
                    return self.err("$'...' is not supported: write @('...')", i, false);
                }
                c @ (b'$' | b'@') if self.takes(start, i) => {
                    let (end, code) = match next {
                        _ if c == b'@' => self.value(i)?,
                        b'{' => self.env(i, ['(', ')'])?, // an error when it isn't set
                        _ => self.dollar(i, false)?,
                    };
                    slots.push(code);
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

    /// Whether the `$` or `@` at `i`, in the word from `start`, takes what follows: a name or a
    /// bracket. An address's `@` (`me@host`, `${USER}@host`) takes no name. Else it is text.
    fn takes(&self, start: usize, i: usize) -> bool {
        let next = self.at(i + 1);
        let dollar = self.b[i] == b'$';
        let before = &self.s[start..i];
        let address = !dollar && before.ends_with(|c| is_xid_continue(c) || c == ')' || c == '}');
        let name = self.s[i + 1..].starts_with(starts_name);
        next == b'(' || dollar && next == b'{' || name && !address
    }

    /// `@name` or `@(expr)`. Returns the position after it and its Python code.
    fn value(&self, i: usize) -> Res<(usize, String)> {
        if self.at(i + 1) != b'(' {
            let end = self.name(i + 1);
            self.note(end, || Cursor::Name);
            return Ok((end, self.s[i + 1..end].into()));
        }
        let mut code = String::from("(");
        let close = self.py(i + 2, true, &mut code)?;
        code.push(')');
        Ok((close + 1, code))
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

    /// After a `$ `, the rest of the line is a command, which goes on after what can't end it.
    #[test]
    fn rest_of_the_line() {
        for (src, code) in [
            ("$ ls -l", r#"__prsh_sh__("", "ls -l")"#),
            ("x = $ ls -l # c", r#"x = __prsh_sh__("$", "ls -l # c")"#),
            ("x = $? ls -l", r#"x = __prsh_sh__("?", "ls -l")"#),
            ("f = lambda: $ ls", r#"f = lambda: __prsh_sh__("$", "ls")"#),
            ("if $? ls:", r#"if __prsh_sh__("?", "ls:")"#), // Python says that a `:` is missing
            ("x = 1; $ ls -l", r#"x = 1; __prsh_sh__("", "ls -l")"#),
            ("$ ls # c\ny", "__prsh_sh__(\"\", \"ls # c\")\ny"),
            ("$? ls -l", r#"__prsh_sh__("?", "ls -l")"#),
            ("$& a", r#"__prsh_sh__("&", "a")"#),
            ("$ a |\nb\nc", "__prsh_sh__(\"\", \"a |\\nb\"\n)\nc"),
            ("$ a | # c\nb\nc", "__prsh_sh__(\"\", \"a | # c\\nb\"\n)\nc"),
            ("$ a \\\nb\nc", "__prsh_sh__(\"\", \"a \\\\\\nb\"\n)\nc"),
            ("$ 'a\nb'\nc", "__prsh_sh__(\"\", \"'a\\nb'\"\n)\nc"),
            (
                "$ $(a\nb)\nc",
                "__prsh_sh__(\"\", \"$(a\\nb)\", __prsh_sh__(\"$\", \"a\\nb\"\n))\nc",
            ),
            ("if a: $ b", r#"if a: __prsh_sh__("", "b")"#),
            // Nothing to run.
            ("$ ", "pass "),
            ("$ # c\n$ \nif a: $ # c", "pass # c\npass \nif a: pass # c"),
        ] {
            assert_eq!(tr(src), code, "{src:?}");
        }
        for (src, pos, incomplete) in [
            ("$", 1, false),
            ("$? # c", 3, false),
            ("x = $ # c", 6, false),
            ("print($ ls)", 10, false),
            ("x = $", 5, false),
            ("$ a; $ b", 3, false),
            ("$ ls >\nx = 3", 6, false),
            ("$ ls |", 6, true),
            ("$ ls | # c", 10, true),
            ("$ ls | &", 7, false),
            ("$ | a", 2, false),
            ("$ a & b", 4, false),
            ("$ a &", 4, false),
            ("$ 'a", 2, true),
            ("$ a \\", 4, true),
        ] {
            let e = translate(src).unwrap_err();
            assert_eq!((e.pos, e.incomplete), (pos, incomplete), "{src:?}");
        }
    }

    /// A name ends at the first character that can't be in one, whatever it is.
    #[test]
    fn names() {
        for (src, code) in [
            ("$ls", r#"__prsh_sh__("", "ls")"#),
            ("for i in $ls:", r#"for i in __prsh_sh__("$", "ls"):"#),
            ("$ls.split()", r#"__prsh_sh__("$", "ls").split()"#),
            ("$pwd+'a'", r#"__prsh_sh__("$", "pwd")+'a'"#),
            ("$pwd/x", r#"__prsh_sh__("$", "pwd")/x"#),
            (
                "[$pwd, $ls]",
                r#"[__prsh_sh__("$", "pwd"), __prsh_sh__("$", "ls")]"#,
            ),
            ("$wl-paste", r#"__prsh_sh__("$", "wl")-paste"#),
            ("$ls -l", r#"__prsh_sh__("$", "ls") -l"#),
            (
                "$?ls and $?é",
                r#"__prsh_sh__("?", "ls") and __prsh_sh__("?", "é")"#,
            ),
            // In a command, also inside a word or `"..."`.
            ("$ a @b.c", r#"__prsh_sh__("", "a @b.c", b)"#),
            (
                "$ a x/@b --c=@d",
                r#"__prsh_sh__("", "a x/@b --c=@d", b, d)"#,
            ),
            ("$ a \"b @c\"", r#"__prsh_sh__("", "a \"b @c\"", c)"#),
            (
                "$ a x$b.c \"$d\"",
                r#"__prsh_sh__("", "a x$b.c \"$d\"", __prsh_sh__("$", "b"), __prsh_sh__("$", "d"))"#,
            ),
            ("$ a @(b)_c", r#"__prsh_sh__("", "a @(b)_c", (b))"#),
            (
                "$ a $b-@c",
                r#"__prsh_sh__("", "a $b-@c", __prsh_sh__("$", "b"), c)"#,
            ),
        ] {
            assert_eq!(tr(src), code, "{src:?}");
        }
        // An address, a `$` or `@` before anything else, `'...'` and a `\` are text.
        for text in [
            "me@b me1@b me_@b é@b \"me@b\"",
            "a@ @ @{u} HEAD@{1} @@ @/x @5 -@ \"@\"",
            "$ a$ \"a$\" $% \"$/\" $? a$?b $@ $$ $5 \"$5\"",
            "'@b $b @(b) $(b) ${B}'",
            r#"\@b \$b \@\(b\) "\@b \$b""#,
        ] {
            let code = tr(&format!("$ a {text}"));
            assert!(code.ends_with("\")"), "{code}");
        }
        assert_eq!(
            tr("$ a ${B}@c @(b)@c"),
            r#"__prsh_sh__("", "a ${B}@c @(b)@c", __prsh_env__("B"), (b))"#
        );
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
            let expected = format!(r#"y = {s} + __prsh_sh__("$", "x")"#);
            assert_eq!(tr(&format!("y = {s} + $(x)")), expected);
        }
    }

    #[test]
    fn statement_or_value() {
        assert_eq!(tr("$(ls -l)"), r#"__prsh_sh__("", "ls -l")"#);
        assert_eq!(
            tr("$(htop)  # comment"),
            r#"__prsh_sh__("", "htop")  # comment"#
        );
        assert_eq!(tr("x = $(ls)"), r#"x = __prsh_sh__("$", "ls")"#);
        assert_eq!(tr("$(a\t\"\u{1}\")"), r#"__prsh_sh__("", "a\t\"\x01\"")"#);
        assert_eq!(tr("if a: $make"), r#"if a: __prsh_sh__("", "make")"#);
        // A lambda's `:` doesn't start a block: its body is a value.
        assert_eq!(
            tr("f = lambda: $(ls)"),
            r#"f = lambda: __prsh_sh__("$", "ls")"#
        );
        assert_eq!(
            tr("g = lambda x=d[1:2]: $(ls)"),
            r#"g = lambda x=d[1:2]: __prsh_sh__("$", "ls")"#
        );
        assert_eq!(
            tr("if lambda: 0: $make"),
            r#"if lambda: 0: __prsh_sh__("", "make")"#
        );
        assert_eq!(
            tr("$(make); $(./run)"),
            r#"__prsh_sh__("", "make"); __prsh_sh__("", "./run")"#
        );
        assert_eq!(
            tr("y = [$(a), $(b)]"),
            r#"y = [__prsh_sh__("$", "a"), __prsh_sh__("$", "b")]"#
        );
        assert_eq!(tr("print($(date))"), r#"print(__prsh_sh__("$", "date"))"#);
        // Alone on its line, but in a bracket.
        assert_eq!(
            tr("x = (\n$(ls)\n)"),
            "x = (\n__prsh_sh__(\"$\", \"ls\")\n)"
        );
        assert_eq!(
            tr("$(ls).splitlines()"),
            r#"__prsh_sh__("$", "ls").splitlines()"#
        );
        // After `$` or its sign: a name, a bracket or a space.
        for (dollar, after) in [
            ("$", "7z ./run ~/run /run \"run\" -l @run \n $"),
            ("$?", "./run"),
            ("$|", ". |"),
        ] {
            for after in after.split(' ') {
                let msg = translate(&format!("{dollar}{after}")).unwrap_err().msg;
                let expected = format!("expected a name, a ( or a space after {dollar}");
                assert_eq!(msg, expected, "{dollar}{after}");
            }
        }
    }

    /// Every sign takes a command in the same three ways (a name, brackets, the rest of the line)
    /// and says what Python gets from it. `$` and `$|` alone on their line give it nothing.
    #[test]
    fn signs() {
        for (sign, value, alone) in [
            ("", "$", ""),
            ("*", "*", "*"),
            ("?", "?", "?"),
            ("!", "!", "!"),
            ("|", "|", ""),
            ("&", "&", "&"),
        ] {
            let call = |sign, text| format!("__prsh_sh__(\"{sign}\", \"{text}\")");
            for (cmd, text) in [("ls", "ls"), ("(ls -l)", "ls -l"), (" ls -l", "ls -l")] {
                let src = format!("${sign}{cmd}");
                assert_eq!(
                    tr(&format!("x = {src}")),
                    format!("x = {}", call(value, text))
                );
                assert_eq!(tr(&src), call(alone, text), "{src}");
            }
            let src = format!("if a: [${sign}ls, ${sign}(a | b)][0]");
            let (ls, ab) = (call(value, "ls"), call(value, "a | b"));
            assert_eq!(tr(&src), format!("if a: [{ls}, {ab}][0]"));
            for wrong in [
                "", " ", "()", "(ls |)", "(ls", "{A", "(| ls)", "(> f)", "(ls &)", "$ls", "@ls",
            ] {
                let src = format!("x = ${sign}{wrong}");
                assert!(translate(&src).is_err(), "{src}");
            }
        }
        for src in ["$?{HOME}", "$**ls", "$?!ls", "$?*(ls)"] {
            assert!(translate(src).is_err(), "{src}");
        }
        // In a command they are only text, or its own `|` and `&`: a sign goes in `@(...)`.
        for text in ["a$*b $? $! $!x", "\"$|ls $&x\"", "grep foo$|wc"] {
            let code = tr(&format!("$ a {text}"));
            assert!(code.ends_with("\")"), "{code}");
        }
        assert_eq!(parse("grep foo$|wc").unwrap().len(), 2);
        for src in [
            "$(a $?(b))",
            "$(a $*(b))",
            "$(a $!(b))",
            "$(a $|(b))",
            "$(a $&(b))",
        ] {
            assert!(translate(src).is_err(), "{src}");
        }
        assert_eq!(
            tr("$ rm @($*ls)"),
            r#"__prsh_sh__("", "rm @($*ls)", (__prsh_sh__("*", "ls")))"#
        );
        // Python's own operators.
        assert_eq!(tr("a|$ls|b"), r#"a|__prsh_sh__("$", "ls")|b"#);
        assert_eq!(tr("2*$*ls"), r#"2*__prsh_sh__("*", "ls")"#);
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
            ("x = $(gi", "gi", &["gi"]),
            ("if $?(gi", "gi", &["gi"]),
            ("$(git sta", "sta", &["git", "sta"]),
            ("$(git ", "", &["git", ""]),
            ("$(git\nsta", "sta", &["git", "sta"]),
            ("$(git \\\nsta", "sta", &["git", "sta"]),
            ("$(ls | gr", "gr", &["gr"]),
            ("$(ls | grep -", "-", &["grep", "-"]),
            ("$(ls $(which l", "l", &["which", "l"]),
            ("$ git sta", "sta", &["git", "sta"]),
            ("$? git\n$ sta", "sta", &["sta"]),
            ("$ ls |\n gr", "gr", &["gr"]),
            ("$ ", "", &[""]),
            ("$(a $(b c) d", "d", &["a", "$(b c)", "d"]),
            ("$*(git sta", "sta", &["git", "sta"]),
            ("$! git sta", "sta", &["git", "sta"]),
            ("$ ./r", "./r", &["./r"]),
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
        for text in ["$(ls @na", "$ ls a/@na", "$ ls \"by @na"] {
            assert_eq!(cursor(text), Cursor::Name, "{text}");
        }
        for (text, start) in [
            ("$ht", 1),
            ("$", 1),
            ("if x: $gi", 7),
            ("x = $gi", 5),
            ("$?gi", 2),
            ("$*", 2),
            ("$(ls $wh", 6),
            ("$ ls x/\"$wh", 9),
        ] {
            assert_eq!(cursor(text), Cursor::Command(start), "{text}");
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
            ("$ ls -la /etc # c", Some("/etc")),
            ("$ls", Some("ls")),
            ("x = $*ls[0]", Some("ls")),
            ("$ cat 'my notes.txt'", Some("'my notes.txt'")),
            ("$ cp a my\\ file", Some("my\\ file")),
            ("$ cat a\\ ", Some("a\\ ")),
            ("$ ls @(names)", Some("@(names)")),
            ("$ echo $(date)", Some("$(date)")),
            ("$ cat a | grep b", Some("b")),
            ("$ ls\n$ echo hi", Some("hi")),
            ("$& sleep 5", Some("5")),
            ("$ ls > out.txt", Some("out.txt")),
            ("$ make all 2>&1", Some("all")),
            ("$ ls \\\n  -la", Some("-la")),
            ("x = $(ls -la).split('a')", Some("-la")),
            ("for f in $|(ls):\n    print(f)", Some("ls")),
            ("x = $| tail -f log", Some("log")),
            ("$ ls -l; pwd", Some("-l")), // up to the error
            ("$()", None),
            ("x = 1", None),
        ];
        for (code, word) in cases {
            assert_eq!(last_word(code), word, "{code:?}");
        }
    }

    #[test]
    fn slots_and_nesting() {
        assert_eq!(
            tr("$(rm @f @(g(1)))"),
            r#"__prsh_sh__("", "rm @f @(g(1))", f, (g(1)))"#
        );
        assert_eq!(
            tr("$(vim $(which prsh))"),
            r#"__prsh_sh__("", "vim $(which prsh)", __prsh_sh__("$", "which prsh"))"#
        );
        assert_eq!(
            tr("$(ls @($(cat f).split()))"),
            r#"__prsh_sh__("", "ls @($(cat f).split())", (__prsh_sh__("$", "cat f").split()))"#
        );
        assert_eq!(
            tr("$(echo \"@(')')\")"),
            r#"__prsh_sh__("", "echo \"@(')')\"", (')'))"#
        );
        assert_eq!(
            tr("$(cp a@(x)b$(c)d${E} me@x '@(y)')"),
            r#"__prsh_sh__("", "cp a@(x)b$(c)d${E} me@x '@(y)'", (x), __prsh_sh__("$", "c"), __prsh_env__("E"))"#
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
        // Where in the source, and whether the input only ends too early.
        for (src, pos, incomplete) in [
            ("$(ls; pwd)", 4, false),
            ("$(make && run)", 7, false),
            ("$(a || b)", 4, false),
            ("x = $(ls", 5, true),
            ("x = $?(ls", 6, true),
            ("$(echo 'x)", 7, true),
            ("$(echo \"x)", 7, true),
            ("$(echo x\\", 8, true),
            ("$(echo @(x", 7, true),
            ("$(ls 2>&1x)", 9, false),
            ("$(ls > # x\n)", 11, false),
            ("$()", 2, false),
            ("$(sleep 5 &)", 10, false),
            ("$(> f)", 5, false),
            ("$(ls | > f)", 10, false),
            ("x = $(ls | )", 11, false),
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
        assert_eq!(p.len(), 2);
        let word = &p[0].words[1];
        assert_eq!(word.parts, [Part::Lit("~/*.rs".into(), false)]);
        assert_eq!(p[1].redirs.len(), 2);
        assert_eq!(p[1].redirs[1].0, RedirKind::ErrToOut);
        let p = parse("echo \"a ${HOME} @(x) @y\" 'b' c\\ d nix#x # comment").unwrap();
        let w = &p[0].words;
        assert_eq!(w.len(), 5);
        assert_eq!(
            w[1].parts,
            [
                Part::Lit("a ".into(), true),
                Part::Slot(0),
                Part::Lit(" ".into(), true),
                Part::Slot(1),
                Part::Lit(" ".into(), true),
                Part::Slot(2),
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
            p[0].words[0].parts,
            [
                Part::Lit("a".into(), false),
                Part::Slot(0),
                Part::Lit("c".into(), false),
                Part::Slot(1),
                Part::Lit("d".into(), true),
                Part::Slot(2),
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
            "f", "é", "\0",
        ];
        let check = |text: &str| {
            for (before, after) in [("", ""), ("$(", ")"), ("$ ", "\nx"), ("f\"{", "}\"")] {
                let src = &format!("{before}{text}{after}");
                let lines = |s: &str| s.matches('\n').count();
                let ok = match std::panic::catch_unwind(|| translate(src)).expect(src) {
                    Ok(out) => lines(&out) == lines(src) && (out == *src || src.contains('$')),
                    Err(e) => src.is_char_boundary(e.pos) && (e.incomplete || src.contains('$')),
                };
                assert!(ok, "{src:?}");
            }
            // The same command with brackets and without, when nothing in it ends either.
            let commands = [("(", ")"), (" ", "\n")].map(|(before, after)| {
                let src = &format!("${before}{text}{after}");
                std::panic::catch_unwind(|| last_word(src).map(str::len)).expect(src);
                let sc = Sc::new(src);
                let (first, slots, end) = sc.shell(2, after.bytes().next()).ok()?;
                let again = format!("  {}", &src[2..end]); // each word in the same place
                let again = format!("{:?}", parse(&again).expect(src));
                assert_eq!(again, format!("{first:?}"), "{src:?}");
                assert_eq!(again.matches("Slot(").count(), slots.len(), "{src:?}");
                (end + 1 == src.len()).then_some(again)
            });
            if let [Some(brackets), Some(line)] = commands {
                assert_eq!(brackets, line, "{text:?}");
            }
            for typed in [text.to_string(), format!("$({text}"), format!("$ {text}")] {
                let at = std::panic::catch_unwind(|| cursor(&typed)).expect(&typed);
                // Not for a `$` or a `@`: alone it is text, and with a name a value.
                if let Cursor::Word {
                    start,
                    mut words,
                    file,
                } = at
                    && !typed.ends_with(['$', '@'])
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
