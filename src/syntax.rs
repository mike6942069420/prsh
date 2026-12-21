//! Source rewriting and shell parsing.
//!
//! `translate` turns prsh code into plain Python, keeping every line on the same line:
//! - `$word` / `$(...)` (and `$?word` / `$?(...)`) become
//!   `__prsh_sh__(mode, "shell text", slot, slot, ...)`
//! - `${NAME}` becomes `__prsh_env__["NAME"]`
//!
//! The shell text is parsed twice by the same parser (`Sc::shell`): once here, to find where
//! the block ends, report syntax errors early and extract the Python slots (`@name`, `@(expr)`,
//! nested `$...`); and once at run time by `parse`, which gets the slot values from Python in
//! the same order.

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
    /// Literal text; `true` when quoted (no glob or `~` expansion).
    Lit(String, bool),
    /// Index of a value passed by Python.
    Slot(usize),
    Env(String),
}
pub type Word = Vec<Part>;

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

#[derive(Debug, Default)]
pub struct Cmd {
    pub words: Vec<Word>,
    pub redirs: Vec<(RedirKind, Option<Word>)>,
}

#[derive(Debug, Default)]
pub struct Pipeline {
    pub cmds: Vec<Cmd>,
    pub background: bool,
    /// Ending with `|`: its output goes to Python, line by line.
    pub stream: bool,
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

/// 1-based line and column of a byte position; the column counts characters, as Python's do.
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
        b' ' | b'\t' | b'\r' | b'\n' | b'|' | b'&' | b';' | b'<' | b'>' | b'(' | b')'
    )
}

/// Characters that end a `$word` written in Python code.
pub fn ends_py_word(c: u8) -> bool {
    is_term(c)
        || matches!(
            c,
            b'[' | b']' | b'{' | b'}' | b',' | b':' | b'\'' | b'"' | b'#'
        )
}

fn is_string_prefix(id: &str) -> bool {
    matches!(
        id.to_ascii_lowercase().as_str(),
        "r" | "u" | "b" | "f" | "t" | "br" | "rb" | "fr" | "rf" | "tr" | "rt"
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
            '\r' => o.push_str("\\r"),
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
}

impl<'a> Sc<'a> {
    fn new(s: &'a str) -> Self {
        Sc { s, b: s.as_bytes() }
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

    fn char_at(&self, i: usize) -> char {
        self.s[i..].chars().next().unwrap_or('\0')
    }

    // ---------------------------------------------------------------- Python level

    /// Copies Python code to `out`, rewriting `$` constructs. With `paren`, stops at the `)`
    /// closing an `@(` and returns its position; otherwise runs to the end of the input.
    fn py(&self, mut i: usize, paren: bool, out: &mut String) -> Res<usize> {
        let start = i;
        let mut copied = i;
        let mut depth = 0usize;
        let mut stmt = !paren; // at the start of a statement
        let mut lambda = false; // the next `:` ends a lambda's parameters, not a block's header
        loop {
            if self.eof(i) {
                if paren {
                    return self.err("missing ) to close @(", start.saturating_sub(2), true);
                }
                out.push_str(&self.s[copied..]);
                return Ok(i);
            }
            match self.b[i] {
                b'#' => {
                    while !self.eof(i) && self.b[i] != b'\n' {
                        i += 1;
                    }
                }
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
                b' ' | b'\t' | b'\r' | b'\x0c' => i += 1,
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
                    stmt = depth == 0 && !paren;
                }
                b':' => {
                    i += 1;
                    stmt = depth == 0 && !paren && self.at(i) != b'=' && !lambda;
                    lambda &= depth != 0;
                }
                b'$' => {
                    out.push_str(&self.s[copied..i]);
                    let (end, code) = self.dollar(i, stmt)?;
                    out.push_str(&code);
                    i = end;
                    copied = i;
                    stmt = false;
                }
                c if is_ident_start(c) || c.is_ascii_digit() => {
                    let j = (i..self.b.len())
                        .find(|&j| !is_ident(self.b[j]))
                        .unwrap_or(self.b.len());
                    let q = self.at(j);
                    if (q == b'\'' || q == b'"') && is_string_prefix(&self.s[i..j]) {
                        let f = self.s[i..j].contains(['f', 'F', 't', 'T']);
                        i = self.string(j, f)?;
                    } else {
                        lambda |= depth == 0 && &self.s[i..j] == "lambda";
                        i = j;
                    }
                    stmt = false;
                }
                _ => {
                    i += 1;
                    stmt = false;
                }
            }
        }
    }

    /// Skips a Python string literal starting at the quote `i`; returns the position after it.
    /// An unterminated one-line string is left for Python to report.
    fn string(&self, i: usize, fstring: bool) -> Res<usize> {
        let q = self.b[i];
        let triple = self.at(i + 1) == q && self.at(i + 2) == q;
        let mut j = if triple { i + 3 } else { i + 1 };
        loop {
            if self.eof(j) {
                return if triple {
                    self.err("unterminated string", i, true)
                } else {
                    Ok(j)
                };
            }
            match self.b[j] {
                b'\\' => j += 2,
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

    /// Skips an f-string replacement field (after its `{`); returns the position after its `}`.
    fn fstring_field(&self, mut j: usize) -> Res<usize> {
        let mut depth = 0usize;
        while !self.eof(j) {
            match self.b[j] {
                b'\'' | b'"' => {
                    j = self.string(j, false)?;
                    continue;
                }
                c if is_ident_start(c) => {
                    let k = (j..self.b.len())
                        .find(|&k| !is_ident(self.b[k]))
                        .unwrap_or(self.b.len());
                    let q = self.at(k);
                    if (q == b'\'' || q == b'"') && is_string_prefix(&self.s[j..k]) {
                        j = self.string(k, self.s[j..k].contains(['f', 'F', 't', 'T']))?;
                    } else {
                        j = k;
                    }
                    continue;
                }
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' => depth = depth.saturating_sub(1),
                b'}' if depth == 0 => return Ok(j + 1),
                b'}' => depth -= 1,
                _ => {}
            }
            j += 1;
        }
        Ok(j)
    }

    /// A `$` in Python code. Returns the position after the construct and its Python code.
    fn dollar(&self, i: usize, stmt: bool) -> Res<(usize, String)> {
        let status = self.at(i + 1) == b'?';
        let d = i + usize::from(status); // the end of `$` or `$?`
        let (text, slots, pipeline, end) = match self.at(d + 1) {
            b'(' => {
                let (p, slots, text_end, after) = self.shell(d + 2, true)?;
                (&self.s[d + 2..text_end], slots, p, after)
            }
            b'{' if !status => return self.env(i),
            c if c != 0 && !ends_py_word(c) => {
                let j = (d + 1..self.b.len())
                    .find(|&j| ends_py_word(self.b[j]) || self.method_call(j))
                    .unwrap_or(self.b.len());
                let text = &self.s[d + 1..j];
                let (p, slots) = sub_shell(text, d + 1)?;
                (text, slots, p, j)
            }
            _ => {
                let sigil = &self.s[i..=d];
                let msg = format!(
                    "expected a command after {sigil} (use {sigil}(...) when it has spaces)"
                );
                return self.err(&msg, i, false);
            }
        };
        // A statement on its own: nothing but spaces or a comment until the end of the statement.
        let mut k = end;
        while matches!(self.at(k), b' ' | b'\t' | b'\r') {
            k += 1;
        }
        let alone = stmt && (self.eof(k) || matches!(self.b[k], b'\n' | b'#' | b';'));
        let ending = if pipeline.background { "&" } else { "|" };
        let mode = match (status, pipeline.background || pipeline.stream) {
            (true, true) => {
                let msg = format!("$? waits for the command: it can't end with {ending}");
                return self.err(&msg, i, false);
            }
            (true, false) => STATUS,
            (false, true) if pipeline.background => BACKGROUND,
            (false, true) if alone => {
                let msg = "nothing reads its lines: use them, as in `for line in $(cmd |):`";
                return self.err(msg, i, false);
            }
            (false, true) => STREAM,
            (false, false) if alone => RUN,
            (false, false) => CAPTURE,
        };
        Ok((end, sh_call(mode, text, &slots)))
    }

    /// `.name(` at `j`: a method call ends a `$word` (`$ls.splitlines()`), other dots belong
    /// to it (`$./run.sh`, `$python3.15`).
    fn method_call(&self, j: usize) -> bool {
        if self.at(j) != b'.' || !is_ident_start(self.at(j + 1)) {
            return false;
        }
        let k = (j + 1..self.b.len())
            .find(|&k| !is_ident(self.b[k]))
            .unwrap_or(self.b.len());
        self.at(k) == b'('
    }

    /// `${NAME}` (Python or shell level); returns the position after `}` and the Python code.
    fn env(&self, i: usize) -> Res<(usize, String)> {
        let name = self.env_name(i)?;
        Ok((
            i + 3 + name.len(),
            format!("__prsh_env__[{}]", py_str(name)),
        ))
    }

    fn env_name(&self, i: usize) -> Res<&'a str> {
        let j = (i + 2..self.b.len())
            .find(|&j| !is_ident(self.b[j]))
            .unwrap_or(self.b.len());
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
                if paren {
                    return self.err("missing ) to close $(", start - 2, true);
                }
                break (i, i);
            }
            if p.background {
                if paren && self.b[i] == b')' {
                    break (i, i + 1);
                }
                return self.err("& must be at the end of the command", i, false);
            }
            match self.b[i] {
                b')' if paren => break (i, i + 1),
                b')' => return self.err("unmatched )", i, false),
                b'#' => {
                    while !self.eof(i) && self.b[i] != b'\n' {
                        i += 1;
                    }
                }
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
                    p.background = true;
                    i += 1;
                }
                b'(' => return self.err("unexpected ( (quote it)", i, false),
                b'<' | b'>' => i = self.redirect(i, &mut cmd, &mut slots)?,
                b'2' if self.at(i + 1) == b'>' => i = self.redirect(i, &mut cmd, &mut slots)?,
                _ => {
                    let (w, j) = self.word(i, &mut slots)?;
                    cmd.words.push(w);
                    i = j;
                }
            }
        };
        if !cmd.words.is_empty() {
            p.cmds.push(cmd);
        } else if cmd.redirs.is_empty() && !p.cmds.is_empty() && !p.background {
            p.stream = true; // nothing after the last `|`
        } else if !cmd.redirs.is_empty() || !p.cmds.is_empty() {
            return self.err("missing command", text_end, false);
        }
        if p.cmds.is_empty() {
            return self.err("empty command", start, false);
        }
        Ok((p, slots, text_end, after))
    }

    fn skip_ws(&self, mut i: usize) -> usize {
        loop {
            match self.at(i) {
                b' ' | b'\t' | b'\r' | b'\n' => i += 1,
                b'\\' if self.at(i + 1) == b'\n' => i += 2,
                _ => return i,
            }
        }
    }

    fn redirect(&self, i: usize, cmd: &mut Cmd, slots: &mut Vec<String>) -> Res<usize> {
        let rest = &self.s[i..];
        let (kind, len) = if rest.starts_with("2>&1") {
            (RedirKind::ErrToOut, 4)
        } else if rest.starts_with("2>>") {
            (RedirKind::ErrAppend, 3)
        } else if rest.starts_with("2>") {
            (RedirKind::Err, 2)
        } else if rest.starts_with("<<<") {
            (RedirKind::HereStr, 3)
        } else if rest.starts_with("<<") {
            return self.err(
                "<< is not supported: use <<< with a Python string",
                i,
                false,
            );
        } else if rest.starts_with("<") {
            (RedirKind::In, 1)
        } else if rest.starts_with(">&") {
            return self.err(">& is not supported (only 2>&1 is)", i, false);
        } else if rest.starts_with(">>") {
            (RedirKind::Append, 2)
        } else {
            (RedirKind::Out, 1)
        };
        let mut j = i + len;
        if kind == RedirKind::ErrToOut {
            cmd.redirs.push((kind, None));
            return Ok(j);
        }
        j = self.skip_ws(j);
        if self.eof(j) || is_term(self.b[j]) {
            return self.err("missing file name after redirection", j, false);
        }
        let (w, end) = self.word(j, slots)?;
        cmd.redirs.push((kind, Some(w)));
        Ok(end)
    }

    /// Parses one word starting at `i`.
    fn word(&self, start: usize, slots: &mut Vec<String>) -> Res<(Word, usize)> {
        let mut parts = Vec::new();
        let mut lit = String::new();
        let mut i = start;
        while !self.eof(i) && !is_term(self.b[i]) {
            match self.b[i] {
                b'\'' => {
                    let Some(len) = self.s[i + 1..].find('\'') else {
                        return self.err("missing ' to close the quote", i, true);
                    };
                    flush(&mut parts, &mut lit);
                    parts.push(Part::Lit(self.s[i + 1..i + 1 + len].to_string(), true));
                    i += len + 2;
                }
                b'"' => {
                    flush(&mut parts, &mut lit);
                    i = self.dquote(i, &mut parts, slots)?;
                }
                b'\\' => {
                    if self.at(i + 1) == b'\n' {
                        i += 2;
                        continue;
                    }
                    if self.eof(i + 1) {
                        return self.err("\\ at the end of the command", i, true);
                    }
                    flush(&mut parts, &mut lit);
                    let c = self.char_at(i + 1);
                    parts.push(Part::Lit(c.to_string(), true));
                    i += 1 + c.len_utf8();
                }
                b'$' if i == start && matches!(self.at(i + 1), b'(' | b'{') => {
                    i = self.sh_dollar(i, &mut parts, slots)?;
                }
                b'$' if i == start && self.at(i + 1) == b'?' => {
                    return self.err("$? is only for Python code, as in `if $?(cmd):`", i, false);
                }
                b'$' if i == start && !self.eof(i + 1) && !is_term(self.b[i + 1]) => {
                    // `$word`: a nested command
                    let j = (i + 1..self.b.len())
                        .find(|&j| is_term(self.b[j]) || matches!(self.b[j], b'\'' | b'"'))
                        .unwrap_or(self.b.len());
                    let text = &self.s[i + 1..j];
                    let (_, nested) = sub_shell(text, i + 1)?;
                    slots.push(sh_call(CAPTURE, text, &nested));
                    parts.push(Part::Slot(slots.len() - 1));
                    i = j;
                }
                b'@' if i == start
                    && (self.at(i + 1) == b'(' || is_ident_start(self.at(i + 1))) =>
                {
                    i = self.slot(i, &mut parts, slots)?;
                }
                _ => {
                    let c = self.char_at(i);
                    lit.push(c);
                    i += c.len_utf8();
                }
            }
        }
        flush(&mut parts, &mut lit);
        Ok((parts, i))
    }

    /// `$(...)` or `${NAME}` inside a shell word.
    fn sh_dollar(&self, i: usize, parts: &mut Vec<Part>, slots: &mut Vec<String>) -> Res<usize> {
        if self.at(i + 1) == b'{' {
            let name = self.env_name(i)?;
            parts.push(Part::Env(name.to_string()));
            return Ok(i + 3 + name.len());
        }
        let (p, nested, text_end, after) = self.shell(i + 2, true)?;
        if p.background || p.stream {
            let ending = if p.background { "&" } else { "|" };
            let msg = format!("a command inside another can't end with {ending}");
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
            let j = (i + 1..self.b.len())
                .find(|&j| !is_ident(self.b[j]))
                .unwrap_or(self.b.len());
            slots.push(self.s[i + 1..j].to_string());
            j
        };
        parts.push(Part::Slot(slots.len() - 1));
        Ok(end)
    }

    /// A double-quoted string starting at `i`; returns the position after the closing quote.
    fn dquote(&self, mut i: usize, parts: &mut Vec<Part>, slots: &mut Vec<String>) -> Res<usize> {
        let start = i;
        let mut lit = String::new();
        i += 1;
        loop {
            if self.eof(i) {
                return self.err("missing \" to close the quote", start, true);
            }
            match self.b[i] {
                b'"' => {
                    if !lit.is_empty() {
                        parts.push(Part::Lit(lit, true));
                    }
                    return Ok(i + 1);
                }
                b'\\' => match self.at(i + 1) {
                    b'\n' => i += 2,
                    c @ (b'"' | b'\\' | b'$' | b'@') => {
                        lit.push(c as char);
                        i += 2;
                    }
                    _ => {
                        lit.push('\\');
                        i += 1;
                    }
                },
                b'$' if matches!(self.at(i + 1), b'(' | b'{') => {
                    if !lit.is_empty() {
                        parts.push(Part::Lit(std::mem::take(&mut lit), true));
                    }
                    i = self.sh_dollar(i, parts, slots)?;
                }
                b'@' if self.at(i + 1) == b'(' => {
                    if !lit.is_empty() {
                        parts.push(Part::Lit(std::mem::take(&mut lit), true));
                    }
                    i = self.slot(i, parts, slots)?;
                }
                _ => {
                    let c = self.char_at(i);
                    lit.push(c);
                    i += c.len_utf8();
                }
            }
        }
    }
}

fn flush(parts: &mut Vec<Part>, lit: &mut String) {
    if !lit.is_empty() {
        parts.push(Part::Lit(std::mem::take(lit), false));
    }
}

/// Parses the text of a `$word` on its own; error positions are shifted by `offset`.
fn sub_shell(text: &str, offset: usize) -> Res<(Pipeline, Vec<String>)> {
    match Sc::new(text).shell(0, false) {
        Ok((p, slots, _, _)) => Ok((p, slots)),
        Err(mut e) => {
            e.pos += offset;
            Err(e)
        }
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

    #[test]
    fn statement_or_value() {
        assert_eq!(tr("$(ls -l)"), r#"__prsh_sh__(0, "ls -l")"#);
        assert_eq!(
            tr("$htop  # comment"),
            r#"__prsh_sh__(0, "htop")  # comment"#
        );
        assert_eq!(tr("x = $(ls)"), r#"x = __prsh_sh__(1, "ls")"#);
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
        assert_eq!(
            tr("$ls.splitlines()"),
            r#"__prsh_sh__(1, "ls").splitlines()"#
        );
        assert_eq!(tr("$./run.sh"), r#"__prsh_sh__(0, "./run.sh")"#);
        assert_eq!(tr("$a.out.strip()"), r#"__prsh_sh__(1, "a.out").strip()"#);
        assert_eq!(tr("$(sleep 5 &)"), r#"__prsh_sh__(2, "sleep 5 &")"#);
        assert_eq!(tr("j = $(sleep 5 &)"), r#"j = __prsh_sh__(2, "sleep 5 &")"#);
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
        assert!(p.stream && p.cmds.len() == 2 && !p.background);
        assert!(!parse("ls | grep x").unwrap().stream);
        // Nothing would read it alone on its line; `$?` and `&` wait for it or don't; a command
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
        assert_eq!(
            tr("$(ssh mike@server 'a@b')"),
            r#"__prsh_sh__(0, "ssh mike@server 'a@b'")"#
        );
    }

    #[test]
    fn lines_are_kept() {
        let out = tr("x = $(ls\n  -l\n  @(a +\n b))\ny = 2");
        assert_eq!(out.matches('\n').count(), 4);
        assert!(out.ends_with("\ny = 2"));
    }

    #[test]
    fn error_columns_count_characters() {
        // `é` is two bytes: Python's columns, where `^` goes, count characters.
        assert_eq!(line_col("x\néé$(", 6), (2, 3));
    }

    #[test]
    fn errors() {
        assert!(translate("$(ls; pwd)").is_err());
        assert!(translate("$(make && run)").is_err());
        assert!(translate("$ ls").is_err());
        for s in ["$(ls", "$(echo 'x)", "$(echo \"x)", "x = '''"] {
            assert!(translate(s).unwrap_err().incomplete, "{s}");
        }
    }

    #[test]
    fn pipeline_structure() {
        let p = parse("ls ~/*.rs | grep -v x > out 2>&1").unwrap();
        assert_eq!(p.cmds.len(), 2);
        assert_eq!(p.cmds[0].words[1], vec![Part::Lit("~/*.rs".into(), false)]);
        assert_eq!(p.cmds[1].redirs.len(), 2);
        assert_eq!(p.cmds[1].redirs[1].0, RedirKind::ErrToOut);
        let p = parse("echo \"a ${HOME} @(x) @y\" 'b' c\\ d nix#x # comment").unwrap();
        let w = &p.cmds[0].words;
        assert_eq!(w.len(), 5);
        assert_eq!(
            w[1],
            vec![
                Part::Lit("a ".into(), true),
                Part::Env("HOME".into()),
                Part::Lit(" ".into(), true),
                Part::Slot(0),
                Part::Lit(" @y".into(), true) // in quotes, only `@(...)` inserts
            ]
        );
        assert_eq!(
            w[3],
            vec![
                Part::Lit("c".into(), false),
                Part::Lit(" ".into(), true),
                Part::Lit("d".into(), false)
            ]
        );
        assert_eq!(w[4], vec![Part::Lit("nix#x".into(), false)]);
    }
}
