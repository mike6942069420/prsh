//! The interactive shell: prompt, history, multi-line input, completion, terminal integration.

use crate::{Outcome, exec, report, run, set_argv, syntax};
use lscolors::LsColors;
use pyo3::prelude::*;
use reedline::{
    Color, ColumnarMenu, Completer, EditCommand, Emacs, FileBackedHistory, KeyCode, KeyModifiers,
    MenuBuilder, Prompt, PromptEditMode, PromptHistorySearch, PromptHistorySearchStatus, Reedline,
    ReedlineEvent, ReedlineMenu, Signal, Span, Suggestion, default_emacs_keybindings,
};
use std::borrow::Cow;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;

pub fn run() -> i32 {
    run::init_job_control();
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    Python::attach(|py| {
        let _ = set_argv(py, vec!["prsh".into()], "");
        let rc = home.join(".prshrc");
        if let Ok(src) = std::fs::read_to_string(&rc)
            && let Err(e) = exec(py, &src, &rc.to_string_lossy(), false)
            && let Outcome::Exit(code) = report(py, e)
        {
            std::process::exit(code);
        }
    });

    // Created readable only by the user, like bash's: commands can hold secrets.
    let file = home.join(".prsh_history");
    let _ = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(&file);
    let history = match FileBackedHistory::with_file(10_000, file) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("prsh: {e}");
            return 1;
        }
    };
    let mut keys = default_emacs_keybindings();
    // Tab completes afresh each time (closing the open menu first); only arrows move in the menu.
    keys.add_binding(
        KeyModifiers::NONE,
        KeyCode::Tab,
        ReedlineEvent::Multiple(vec![
            ReedlineEvent::Esc,
            ReedlineEvent::Menu("completion".into()),
        ]),
    );
    // Enter goes to `enter`, unless it takes a completion, or a Ctrl-R match (during the search
    // `Multiple` doesn't apply).
    keys.add_binding(
        KeyModifiers::NONE,
        KeyCode::Enter,
        ReedlineEvent::UntilFound(vec![
            ReedlineEvent::MenuAccept,
            ReedlineEvent::Multiple(vec![ReedlineEvent::ExecuteHostCommand(String::new())]),
            ReedlineEvent::Enter,
        ]),
    );
    // Ctrl-X switches shell mode (closing the menu; nothing during Ctrl-R).
    keys.add_binding(
        KeyModifiers::CONTROL,
        KeyCode::Char('x'),
        ReedlineEvent::Multiple(vec![
            ReedlineEvent::Esc,
            ReedlineEvent::ExecuteHostCommand("mode".into()),
        ]),
    );
    let mut rl = Reedline::create()
        .use_bracketed_paste(true)
        .with_history(Box::new(history))
        .with_completer(Box::new(Shell))
        .with_quick_completions(true)
        .with_partial_completions(true)
        .with_menu(ReedlineMenu::EngineCompleter(Box::new(
            ColumnarMenu::default()
                .with_name("completion")
                .with_text_style(Default::default()) // plain, or the file's color
                .with_match_text_style(Default::default())
                .with_marker(""), // in place of the prompt indicator (none), so the line stays put
        )))
        .with_edit_mode(Box::new(Emacs::new(keys)));
    let user = std::env::var("USER").unwrap_or_default();
    let mut host = [0u8; 256];
    unsafe { libc::gethostname(host.as_mut_ptr().cast(), host.len()) };
    let host = String::from_utf8_lossy(&host[..host.iter().position(|&c| c == 0).unwrap_or(0)])
        .into_owned();

    let mut shell = true;
    loop {
        run::reap_jobs();
        let dir = short_dir();
        let (ps1, ps2) = Python::attach(|py| (python_prompt(py, "ps1"), python_prompt(py, "ps2")));
        let mut prompt = ShellPrompt {
            ps1: ps1.unwrap_or_else(|| format!("\x1b[92m[{user}@{host}:{dir}]@\x1b[0m ")),
            ps2: ps2.unwrap_or_default(),
            shell,
        };
        terminal_marks(&host, &dir);
        rl = switch_line(rl, shell); // in shell mode, the line starts as `$()`, the cursor inside
        let signal = loop {
            match rl.read_line(&prompt) {
                Ok(Signal::HostCommand(c)) if c == "mode" => {
                    shell = !shell;
                    prompt.shell = shell;
                    rl = switch_line(rl, shell);
                }
                Ok(Signal::HostCommand(_)) => rl = enter(rl),
                other => break other,
            }
        };
        rl = rl.with_immediately_accept(false);
        match signal {
            Ok(Signal::Success(line)) => {
                if line.is_empty() {
                    continue;
                }
                let _ = rl.sync_history();
                osc("133;C");
                let outcome = Python::attach(|py| {
                    let r = exec(py, &line, "<stdin>", true).map_err(|e| report(py, e));
                    run::flush_python(py);
                    r
                });
                match outcome {
                    Err(Outcome::Exit(code)) => return code,
                    Err(Outcome::Interrupted) => println!(), // after the terminal's ^C
                    _ => {}
                }
            }
            Ok(Signal::CtrlD) => return 0,
            Ok(_) => continue,
            Err(e) => {
                eprintln!("prsh: {e}");
                return 1;
            }
        }
    }
}

/// Works on the cursor's line, trimmed (keeping its indentation in a block). To shell mode, it goes
/// in `$()` unless it is one command already; back, one comes out of its `$()` or `$`. The cursor
/// stays on its character.
fn switch_line(mut rl: Reedline, shell: bool) -> Reedline {
    let input = rl.current_buffer_contents();
    let pos = rl.current_insertion_point();
    let start = input[..pos].rfind('\n').map_or(0, |i| i + 1);
    let end = input[pos..].find('\n').map_or(input.len(), |i| pos + i);
    let line = input[start..end].trim();
    let spaces = input[start..end].len() - input[start..end].trim_start().len();
    let indent = input
        .get(start..start + spaces)
        .filter(|_| start > 0)
        .unwrap_or("");
    let pos = (pos - start).saturating_sub(spaces).min(line.len());
    let (line, pos) = match syntax::command(line) {
        Some((text, start)) if !shell => {
            (text.to_string(), pos.saturating_sub(start).min(text.len()))
        }
        None if shell => (format!("$({line})"), pos + 2),
        _ => (line.to_string(), pos),
    };
    let position = start + indent.len() + pos;
    let input = format!("{}{indent}{line}{}", &input[..start], &input[end..]);
    rl.run_edit_commands(&[
        EditCommand::Clear,
        EditCommand::InsertString(input),
        EditCommand::MoveToPosition {
            position,
            select: false,
        },
    ]);
    rl
}

/// Enter runs the input, wherever the cursor is, unless it is `unfinished`: then it adds a line
/// after the cursor's, indented like it (one level more after `:`).
fn enter(mut rl: Reedline) -> Reedline {
    let input = rl.current_buffer_contents();
    if !unfinished(input) {
        let input = input.trim_end().to_string();
        rl.run_edit_commands(&[EditCommand::Clear, EditCommand::InsertString(input)]);
        return rl.with_immediately_accept(true); // the next `read_line` returns the input
    }
    let pos = rl.current_insertion_point();
    let start = input[..pos].rfind('\n').map_or(0, |i| i + 1);
    let line = input[start..].split('\n').next().unwrap_or("");
    let mut indent: String = line.chars().take_while(|c| c.is_whitespace()).collect();
    if line.trim_end().ends_with(':') {
        indent.push_str("    ");
    }
    rl.run_edit_commands(&[
        EditCommand::MoveToLineEnd { select: false },
        EditCommand::InsertString(format!("\n{indent}")),
    ]);
    rl
}

/// `str(sys.ps1)` or `str(sys.ps2)`, evaluated before each prompt, when `.prshrc` sets it. If that
/// fails, the traceback is printed and the default is used.
fn python_prompt(py: Python, name: &str) -> Option<String> {
    let value = py.import("sys").ok()?.getattr(name).ok()?;
    let text = value.str().and_then(|s| s.extract());
    run::flush_python(py);
    text.map_err(|e| {
        if let Outcome::Interrupted = report(py, e) {
            println!(); // after the terminal's ^C
        }
    })
    .ok()
}

/// The prompt as text: colors are escape sequences in it, as in Python's own `sys.ps1`.
struct ShellPrompt {
    ps1: String,
    ps2: String,
    /// Shell mode: the space that ends `ps1` shows as a red dot.
    shell: bool,
}

impl Prompt for ShellPrompt {
    fn render_prompt_left(&self) -> Cow<'_, str> {
        match self.ps1.strip_suffix(' ') {
            Some(ps1) if self.shell => Cow::Owned(format!("{ps1}\x1b[91m•\x1b[0m")),
            _ => Cow::Borrowed(&self.ps1),
        }
    }
    fn render_prompt_right(&self) -> Cow<'_, str> {
        Cow::Borrowed("")
    }
    fn render_prompt_indicator(&self, _: PromptEditMode) -> Cow<'_, str> {
        Cow::Borrowed("")
    }
    fn render_prompt_multiline_indicator(&self) -> Cow<'_, str> {
        Cow::Borrowed(&self.ps2)
    }
    fn render_prompt_history_search_indicator(&self, s: PromptHistorySearch) -> Cow<'_, str> {
        let failing = match s.status {
            PromptHistorySearchStatus::Passing => "",
            PromptHistorySearchStatus::Failing => "failing ",
        };
        Cow::Owned(format!("({failing}search: {}) ", s.term))
    }
    fn get_prompt_color(&self) -> Color {
        Color::Default
    }
    fn get_prompt_multiline_color(&self) -> Color {
        Color::Default
    }
}

/// The current directory as shown in the prompt and the title: `~` or its last component, with
/// control characters, which the terminal would act on, shown as `?`.
fn short_dir() -> String {
    let cwd = std::env::current_dir().unwrap_or_default();
    if std::env::var_os("HOME").is_some_and(|h| cwd == h) {
        return "~".into();
    }
    let name = cwd.file_name().unwrap_or(cwd.as_os_str()).to_string_lossy();
    name.replace(char::is_control, "?")
}

fn osc(seq: &str) {
    if unsafe { libc::isatty(1) } == 1 {
        print!("\x1b]{seq}\x1b\\");
        let _ = std::io::stdout().flush();
    }
}

/// Tells the terminal where the prompt starts (OSC 133), the current directory (OSC 7, so new
/// windows open there) and the window title.
fn terminal_marks(host: &str, dir: &str) {
    let cwd = std::env::current_dir().unwrap_or_default();
    let mut path = String::new();
    for &c in cwd.as_os_str().as_bytes() {
        if c.is_ascii_alphanumeric() || b"/._~-".contains(&c) {
            path.push(c as char);
        } else {
            path.push_str(&format!("%{c:02X}"));
        }
    }
    osc("133;A");
    osc(&format!("7;file://{host}{path}"));
    osc(&format!("2;prsh {dir}"));
}

struct Shell;

/// Whether Enter should add a line rather than run: an open bracket or quote, a line ending with
/// `:`, or an indented line of a block (an empty line ends the block).
fn unfinished(input: &str) -> bool {
    let code = match syntax::translate(input) {
        Ok(code) => code,
        Err(e) => return e.incomplete,
    };
    let last = input.rsplit('\n').next().unwrap_or("");
    if last.trim().is_empty() {
        return false; // an empty line ends a block
    }
    if last.starts_with([' ', '\t']) {
        return true;
    }
    Python::attach(|py| {
        let builtins = py.import("builtins")?;
        let with_newline = format!("{code}\n"); // a compound statement needs its final newline
        if builtins
            .call_method1("compile", (with_newline, "<stdin>", "single"))
            .is_ok()
        {
            return Ok(false);
        }
        // Not valid yet: codeop tells "could still become valid" (None) from a real error.
        let r = py
            .import("codeop")?
            .call_method1("compile_command", (&code, "<stdin>", "single"));
        PyResult::Ok(r.is_ok_and(|r| r.is_none()))
    })
    .unwrap_or(false)
}

enum Ctx {
    /// Inside a string or comment: nothing to complete.
    Nothing,
    Python,
    /// First word of a command, starting at this position.
    Command(usize),
    /// Another word of a command, starting at this position.
    Argument(usize),
}

enum Frame {
    Py,
    Sh {
        first: bool,
        in_word: bool,
        start: usize,
    },
}

/// Finds out what the text before the cursor is in the middle of.
fn context(s: &str) -> Ctx {
    let b = s.as_bytes();
    let mut stack = vec![Frame::Py];
    let mut quote = None;
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let next = b.get(i + 1).copied();
        if let Some(q) = quote {
            if c == b'\\' {
                i += 1;
            } else if c == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        let top = stack.len() - 1;
        match &mut stack[top] {
            Frame::Py => match c {
                b'#' => return Ctx::Nothing,
                b'\'' | b'"' => quote = Some(c),
                b'$' if next == Some(b'(') => {
                    stack.push(Frame::Sh {
                        first: true,
                        in_word: false,
                        start: i + 2,
                    });
                    i += 1;
                }
                b'$' if next != Some(b'{') => {
                    if !b[i + 1..].iter().any(|&c| syntax::ends_py_word(c)) {
                        return Ctx::Command(i + 1);
                    }
                }
                b'(' | b'[' | b'{' => stack.push(Frame::Py),
                b')' | b']' | b'}' if top > 0 => {
                    stack.pop();
                }
                _ => {}
            },
            Frame::Sh {
                first,
                in_word,
                start,
            } => match c {
                b' ' | b'\t' | b'\n' | b'<' | b'>' => {
                    if *in_word || c == b'<' || c == b'>' {
                        *first = false;
                    }
                    *in_word = false;
                }
                b'|' => {
                    *first = true;
                    *in_word = false;
                }
                b')' => {
                    stack.pop();
                }
                b'@' if next == Some(b'(') && !*in_word => {
                    *in_word = true;
                    stack.push(Frame::Py);
                    i += 1;
                }
                b'$' if next == Some(b'(') => {
                    *in_word = true;
                    stack.push(Frame::Sh {
                        first: true,
                        in_word: false,
                        start: i + 2,
                    });
                    i += 1;
                }
                b'\\' | b'\'' | b'"' => {
                    if !*in_word {
                        *in_word = true;
                        *start = i;
                    }
                    if c == b'\\' {
                        i += 1;
                    } else {
                        quote = Some(c);
                    }
                }
                _ => {
                    if !*in_word {
                        *in_word = true;
                        *start = i;
                    }
                }
            },
        }
        i += 1;
    }
    match stack.last() {
        Some(Frame::Sh {
            first,
            in_word,
            start,
        }) => {
            let start = if *in_word { *start } else { s.len() };
            if *first && quote.is_none() {
                Ctx::Command(start)
            } else {
                Ctx::Argument(start)
            }
        }
        _ if quote.is_some() => Ctx::Nothing,
        _ => Ctx::Python,
    }
}

impl Completer for Shell {
    fn complete(&mut self, line: &str, pos: usize) -> reedline::CompletionResult {
        let before = &line[..pos];
        let ctx = context(before);
        let shell = !matches!(ctx, Ctx::Python);
        let (start, mut found) = match ctx {
            Ctx::Nothing => (pos, Vec::new()),
            Ctx::Command(start) if !before[start..].contains('/') => {
                (start, commands(&before[start..]))
            }
            Ctx::Command(start) | Ctx::Argument(start) => (start, files(&before[start..])),
            Ctx::Python => python_names(before),
        };
        for s in &mut found {
            s.span = Span::new(start, pos);
            // As in bash: a command or file is followed by a space once taken; a directory isn't.
            s.append_whitespace = shell && !s.value.ends_with('/');
        }
        reedline::CompletionResult::fresh(found)
    }
}

/// Paths starting with `word` (unquoted first), escaped for the shell; directories end with `/`.
/// The menu shows their names, colored like `ls` does (`LS_COLORS`).
fn files(word: &str) -> Vec<Suggestion> {
    let mut path = String::new();
    let mut chars = word.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' | '"' => {}
            '\\' => path.extend(chars.next()),
            c => path.push(c),
        }
    }
    let (dir, prefix) = path
        .rsplit_once('/')
        .map_or(("", path.as_str()), |(d, p)| (d, p));
    let dir = if path.contains('/') {
        format!("{dir}/")
    } else {
        String::new()
    };
    let home = std::env::var("HOME").unwrap_or_default();
    let real = match dir.strip_prefix('~') {
        Some(rest) if rest.starts_with('/') => format!("{home}{rest}"),
        _ => dir.clone(),
    };
    let Ok(entries) = std::fs::read_dir(if real.is_empty() { "." } else { &real }) else {
        return Vec::new();
    };
    let colors = LsColors::from_env().unwrap_or_default();
    let mut found = Vec::new();
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !name.starts_with(prefix) {
            continue;
        }
        let mut value = String::new();
        for c in format!("{dir}{name}").chars() {
            if c.is_whitespace() || "'\"\\|&;<>()*?[]$@#".contains(c) {
                value.push('\\');
            }
            value.push(c);
        }
        let slash = if e.path().is_dir() { "/" } else { "" };
        found.push(Suggestion {
            value: value + slash,
            display_override: Some(name + slash),
            style: colors
                .style_for_path(e.path())
                .map(|s| s.to_nu_ansi_term_style()),
            ..Default::default()
        });
    }
    found.sort_by(|a, b| a.value.cmp(&b.value));
    found
}

fn suggestions(mut names: Vec<String>) -> Vec<Suggestion> {
    names.sort();
    names.dedup();
    names
        .into_iter()
        .map(|value| Suggestion {
            value,
            ..Default::default()
        })
        .collect()
}

/// Builtins and executables on PATH starting with `prefix`.
fn commands(prefix: &str) -> Vec<Suggestion> {
    use std::os::unix::fs::PermissionsExt;
    let mut names: Vec<String> = run::builtin_names()
        .iter()
        .filter(|n| n.starts_with(prefix))
        .map(|n| n.to_string())
        .collect();
    let path = std::env::var_os("PATH").unwrap_or_default();
    for dir in std::env::split_paths(&path) {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with(prefix)
                && std::fs::metadata(e.path())
                    .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            {
                names.push(name);
            }
        }
    }
    suggestions(names)
}

/// Python names (or attributes after a dot) starting with the word before the cursor.
fn python_names(before: &str) -> (usize, Vec<Suggestion>) {
    let start = before
        .char_indices()
        .rev()
        .find(|&(_, c)| !(c.is_alphanumeric() || c == '_' || c == '.'))
        .map_or(0, |(i, c)| i + c.len_utf8());
    let word = &before[start..];
    if word.is_empty() || word.starts_with(|c: char| c.is_ascii_digit() || c == '.') {
        return (before.len(), Vec::new());
    }
    Python::attach(|py| {
        let found = (|| -> PyResult<(usize, Vec<String>)> {
            let globals = py.import("__main__")?.dict();
            let builtins = py.import("builtins")?;
            if let Some(dot) = word.rfind('.') {
                let mut names = word[..dot].split('.');
                let first = names.next().unwrap_or_default();
                let mut obj = match globals.get_item(first)? {
                    Some(o) => o,
                    None => builtins.getattr(first)?,
                };
                for n in names {
                    obj = obj.getattr(n)?;
                }
                let attr = &word[dot + 1..];
                let all: Vec<String> = obj.dir()?.extract()?;
                let names = all
                    .into_iter()
                    .filter(|n| n.starts_with(attr) && (!attr.is_empty() || !n.starts_with('_')));
                return Ok((start + dot + 1, names.collect()));
            }
            let mut all: Vec<String> = globals.keys().extract()?;
            all.extend(builtins.dir()?.extract::<Vec<String>>()?);
            all.extend(
                py.import("keyword")?
                    .getattr("kwlist")?
                    .extract::<Vec<String>>()?,
            );
            Ok((
                start,
                all.into_iter().filter(|n| n.starts_with(word)).collect(),
            ))
        })();
        match found {
            Ok((s, names)) => (s, suggestions(names)),
            Err(_) => (before.len(), Vec::new()),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_completion() {
        let dir = std::env::temp_dir().join(format!("prsh-files-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("my dir")).unwrap();
        std::fs::write(dir.join("my file"), "").unwrap();
        std::fs::write(dir.join(".hidden"), "").unwrap();
        let found = files(&format!("{}/", dir.display()));
        let _ = std::fs::remove_dir_all(&dir);
        let shown: Vec<_> = found.iter().map(|s| s.display_value()).collect();
        assert_eq!(shown, [".hidden", "my dir/", "my file"]);
        assert!(found[1].value.ends_with("/my\\ dir/"), "{}", found[1].value);
        assert!(found[1].style.is_some(), "directories are colored");
    }

    #[test]
    fn completion_context() {
        let kind = |s: &str| match context(s) {
            Ctx::Nothing => "nothing".to_string(),
            Ctx::Python => "python".to_string(),
            Ctx::Command(start) => format!("command:{}", &s[start..]),
            Ctx::Argument(start) => format!("argument:{}", &s[start..]),
        };
        assert_eq!(kind("pri"), "python");
        assert_eq!(kind("$ht"), "command:ht");
        assert_eq!(kind("x = $(gi"), "command:gi");
        assert_eq!(kind("$(git sta"), "argument:sta");
        assert_eq!(kind("$(ls | gr"), "command:gr");
        assert_eq!(kind("$(ls @(os.pa"), "python");
        assert_eq!(kind("$(ls @(f(1)) sr"), "argument:sr");
        assert_eq!(kind("$(ls) + le"), "python");
        assert_eq!(kind("'$(ls"), "nothing");
        assert_eq!(kind("x  # $(ls"), "nothing");
        assert_eq!(kind("$(cat \"my fi"), "argument:\"my fi");
        assert_eq!(kind("$(cat my\\ fi"), "argument:my\\ fi");
        assert_eq!(kind("$(\\ls"), "command:\\ls");
    }
}
