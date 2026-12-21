//! Tab completion: Python names, commands, files, prsh's own commands, and the completion files of
//! other programs (`<command>.prsh`, defining `complete(words)`).

use crate::{compile, run, syntax};
use lscolors::LsColors;
use pyo3::exceptions::{PyKeyboardInterrupt, PyNameError};
use pyo3::prelude::*;
use pyo3::types::PyDict;
use reedline::{Completer, Span, Suggestion};
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::{LazyLock, Mutex, OnceLock};

/// Cleared by `--no-completions`: completion files are never looked for.
pub static FILES: AtomicBool = AtomicBool::new(true);

/// Where errors of completion files go: printed above the line being edited.
pub static ERRORS: OnceLock<SyncSender<String>> = OnceLock::new();

/// The completion files loaded so far (`None`: none, or it failed), and those whose error was shown.
#[derive(Default)]
struct Files {
    loaded: HashMap<String, Option<Py<PyAny>>>,
    reported: HashSet<String>,
}

static LOADED: LazyLock<Mutex<Files>> = LazyLock::new(Default::default);

fn loaded() -> std::sync::MutexGuard<'static, Files> {
    LOADED.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct Shell;

impl Completer for Shell {
    fn complete(&mut self, line: &str, pos: usize) -> reedline::CompletionResult {
        let before = &line[..pos];
        let ctx = context(before);
        let shell = !matches!(ctx, Ctx::Python);
        let (start, mut found) = match ctx {
            Ctx::Nothing => (pos, Vec::new()),
            // `@name`: a Python name (only a name: `@x.y` is x's value, then `.y`); a bare `@`:
            // the session's own names.
            Ctx::Command(start) | Ctx::Argument { start, .. }
                if before[start..]
                    .strip_prefix('@')
                    .is_some_and(|name| name.chars().all(|c| c.is_alphanumeric() || c == '_')) =>
            {
                if pos == start + 1 {
                    (pos, suggestions(own_names()))
                } else {
                    python_names(before)
                }
            }
            Ctx::Command(start) if !before[start..].contains('/') => {
                (start, suggestions(commands(&before[start..])))
            }
            Ctx::Command(start) => (start, files(&before[start..], Kind::Programs)),
            Ctx::Argument {
                start, file: true, ..
            } => (start, files(&before[start..], Kind::All)),
            Ctx::Argument { start, words, .. } => {
                let typed = &before[start..];
                let mut words: Vec<String> =
                    words.iter().map(|&(a, b)| unquote(&before[a..b])).collect();
                words.push(unquote(typed));
                let found = completing(|| found(&words));
                let typed_word = words.pop().unwrap_or_default();
                (
                    start,
                    match found {
                        Found::Files(kind) => files(typed, kind),
                        Found::Words(w) => suggestions(
                            w.into_iter()
                                .filter(|w| w.starts_with(&typed_word))
                                .collect(),
                        ),
                    },
                )
            }
            Ctx::Python => python_names(before),
        };
        for s in &mut found {
            s.span = Span::new(start, pos);
            // As in bash: a command, file or word is followed by a space once taken, unless more
            // is expected after it: a directory's `/`, an option's `=`, a host's `:` (scp).
            s.append_whitespace = shell && !s.value.ends_with(['/', '=', ':']);
        }
        reedline::CompletionResult::fresh(found)
    }
}

/// What completes the last of `words`.
enum Found {
    Files(Kind),
    Words(Vec<String>),
}

/// Runs what may call completion files (`found`). Their commands then leave the terminal to the
/// line editor (`run::COMPLETING`), and Ctrl-C, a key in the editor's raw mode, sends SIGINT again,
/// so it stops a command or a loop that takes too long; Ctrl-Z and Ctrl-\ stay keys.
fn completing<T>(f: impl FnOnce() -> T) -> T {
    let mut saved: libc::termios = unsafe { std::mem::zeroed() };
    let terminal = unsafe { libc::tcgetattr(0, &mut saved) } == 0;
    if terminal {
        let mut modes = saved;
        modes.c_lflag |= libc::ISIG;
        modes.c_cc[libc::VQUIT] = 0; // disabled
        modes.c_cc[libc::VSUSP] = 0;
        unsafe { libc::tcsetattr(0, libc::TCSANOW, &modes) };
    }
    run::COMPLETING.store(true, Ordering::Relaxed);
    let found = f();
    run::COMPLETING.store(false, Ordering::Relaxed);
    if terminal {
        unsafe { libc::tcsetattr(0, libc::TCSANOW, &saved) };
    }
    // A Ctrl-C that came after the file's last Python line is still pending: drop it here, or it
    // would stop the next command.
    Python::attach(|py| drop(py.check_signals()));
    found
}

/// Completes the last of `words`, a command line: command names for the first word, then prsh's
/// own commands, or the command's completion file.
fn found(words: &[String]) -> Found {
    let [first, rest @ ..] = words else {
        return Found::Files(Kind::All);
    };
    let Some(word) = rest.last() else {
        return Found::Words(commands(first));
    };
    let name = Path::new(first)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    match name.as_str() {
        "cd" => Found::Files(Kind::Dirs),
        "fg" | "bg" => Found::Words(run::job_ids()),
        "prsh" if word.starts_with('-') => {
            Found::Words(crate::OPTIONS.iter().map(|o| o.to_string()).collect())
        }
        "prsh" | "" => Found::Files(Kind::All),
        _ if !FILES.load(Ordering::Relaxed) => Found::Files(Kind::All),
        _ => Python::attach(|py| from_file(py, &name, words))
            .map_or(Found::Files(Kind::All), Found::Words),
    }
}

/// `prsh_complete(words)`, given to completion files: completes `words` as a command line of its
/// own (`sudo.prsh`: `return prsh_complete(words[1:])`). A list, or `None` for files.
#[pyfunction]
fn prsh_complete(words: Vec<String>) -> Option<Vec<String>> {
    match found(&words) {
        Found::Words(w) => Some(w),
        Found::Files(_) => None,
    }
}

/// Calls the `complete` of `name`'s completion file. `None`: there is none, it returned `None`,
/// or it failed (shown once). Stopped by Ctrl-C, loading or running: nothing.
fn from_file(py: Python, name: &str, words: &[String]) -> Option<Vec<String>> {
    let result = (|| -> PyResult<Option<Vec<String>>> {
        let Some(complete) = function(py, name)? else {
            return Ok(None);
        };
        let r = complete.bind(py).call1((words.to_vec(),))?;
        if r.is_none() {
            return Ok(None);
        }
        r.try_iter()?
            .map(|w| w?.extract())
            .collect::<PyResult<_>>()
            .map(Some)
    })();
    result.unwrap_or_else(|e| {
        if e.is_instance_of::<PyKeyboardInterrupt>(py) {
            return Some(Vec::new());
        }
        report_once(py, name, e);
        None
    })
}

/// The `complete` function of `name`'s completion file, loaded at its first use. Its error is
/// given once: it is kept as no function, unless Ctrl-C stopped it, to be loaded again.
fn function(py: Python, name: &str) -> PyResult<Option<Py<PyAny>>> {
    if let Some(f) = loaded().loaded.get(name) {
        return Ok(f.as_ref().map(|f| f.clone_ref(py)));
    }
    // Not locked while it runs: the file's code may call `prsh_complete`.
    let path = folders()
        .into_iter()
        .map(|d| d.join(format!("{name}.prsh")))
        .find(|p| p.is_file());
    let f = path.map(|path| load(py, &path)).transpose();
    if let Err(e) = &f
        && e.is_instance_of::<PyKeyboardInterrupt>(py)
    {
        return f;
    }
    let kept = f
        .as_ref()
        .ok()
        .and_then(|f| f.as_ref())
        .map(|f| f.clone_ref(py));
    loaded().loaded.insert(name.to_string(), kept);
    f
}

/// The folders completion files are looked up in, the first match winning: the user's, then
/// `prsh/completions` in each folder of `XDG_DATA_DIRS`. Absolute ones only: Tab must never run a
/// file found relative to the current folder, which may come with what is being worked on.
fn folders() -> Vec<PathBuf> {
    let var = |name| std::env::var_os(name).filter(|v| !v.is_empty());
    let config = var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| var("HOME").map(|h| PathBuf::from(h).join(".config")));
    let data = var("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    config
        .into_iter()
        .chain(std::env::split_paths(&data))
        .filter(|p| p.is_absolute())
        .map(|d| d.join("prsh").join("completions"))
        .collect()
}

/// Runs a completion file in a namespace of its own, which has `prsh_complete`, and returns its
/// `complete`.
fn load(py: Python, path: &Path) -> PyResult<Py<PyAny>> {
    let file = path.to_string_lossy();
    let src = std::fs::read_to_string(path)?;
    let (_, code) = compile(py, &src, &file, false)?;
    let ns = PyDict::new(py);
    ns.set_item("__file__", &*file)?;
    ns.set_item("prsh_complete", wrap_pyfunction!(prsh_complete, py)?)?;
    py.import("builtins")?.call_method1("exec", (code, &ns))?;
    match ns.get_item("complete")? {
        Some(f) => Ok(f.unbind()),
        None => Err(PyNameError::new_err(format!(
            "{file} defines no complete(words)"
        ))),
    }
}

/// Shows an error of `name`'s completion file, once per session, above the line being edited.
fn report_once(py: Python, name: &str, e: PyErr) {
    if !loaded().reported.insert(name.to_string()) {
        return;
    }
    let text = py
        .import("traceback")
        .and_then(|t| t.call_method1("format_exception", (e.value(py),)))
        .and_then(|lines| lines.extract::<Vec<String>>())
        .map_or_else(|_| e.to_string(), |lines| lines.concat());
    match ERRORS.get() {
        Some(errors) => drop(errors.try_send(text.trim_end().to_string())),
        None => eprintln!("{}", text.trim_end()),
    }
}

enum Ctx {
    /// Inside a string or comment: nothing to complete.
    Nothing,
    Python,
    /// First word of a command, starting at this position.
    Command(usize),
    /// Another word of a command, starting at `start`; `words` are the command's words before it
    /// (without redirections), and `file` tells it is a redirection's file.
    Argument {
        start: usize,
        words: Vec<(usize, usize)>,
        file: bool,
    },
}

enum Frame {
    Py,
    Sh {
        first: bool,
        in_word: bool,
        start: usize,
        words: Vec<(usize, usize)>,
        redirect: bool,
    },
}

/// Finds out what the text before the cursor is in the middle of.
fn context(s: &str) -> Ctx {
    let b = s.as_bytes();
    let mut stack = vec![Frame::Py];
    let mut quote = None;
    let mut i = 0;
    let shell = |start| Frame::Sh {
        first: true,
        in_word: false,
        start,
        words: Vec::new(),
        redirect: false,
    };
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
                b'$' => {
                    let k = i + 1 + usize::from(next == Some(b'?')); // after `$` or `$?`
                    match b.get(k) {
                        Some(b'(') => {
                            stack.push(shell(k + 1));
                            i = k;
                        }
                        Some(b'{') => {}
                        _ if !b[k..].iter().any(|&c| syntax::ends_py_word(c)) => {
                            return Ctx::Command(k);
                        }
                        _ => {}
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
                words,
                redirect,
            } => {
                // A word ends: it is one of the command's, or a redirection's file (or the `2` of
                // `2>`), which isn't.
                let mut end = |op: bool| {
                    if *in_word {
                        if *redirect {
                            *redirect = false;
                        } else if !(op && c == b'>' && &s[*start..i] == "2") {
                            words.push((*start, i));
                        }
                        *first = false;
                    }
                    *in_word = false;
                };
                match c {
                    b' ' | b'\t' | b'\n' => end(false),
                    b'<' | b'>' => {
                        end(true);
                        *redirect = true;
                        *first = false;
                    }
                    b'|' => {
                        *first = true;
                        *in_word = false;
                        *redirect = false;
                        words.clear();
                    }
                    b')' => {
                        stack.pop();
                    }
                    b'@' | b'$' if next == Some(b'(') => {
                        if !*in_word {
                            *in_word = true;
                            *start = i;
                        }
                        stack.push(if c == b'@' { Frame::Py } else { shell(i + 2) });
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
                }
            }
        }
        i += 1;
    }
    match stack.pop() {
        Some(Frame::Sh {
            first,
            in_word,
            start,
            words,
            redirect,
        }) => {
            let start = if in_word { start } else { s.len() };
            if first && quote.is_none() {
                Ctx::Command(start)
            } else {
                Ctx::Argument {
                    start,
                    words,
                    file: redirect,
                }
            }
        }
        _ if quote.is_some() => Ctx::Nothing,
        _ => Ctx::Python,
    }
}

/// The last word of a history entry that is one command (`syntax::command`), as written, for Alt-.
/// The `&` or `|` that ends a command isn't a word, nor the `&1` of `2>&1`.
pub fn last_word(entry: &str) -> Option<&str> {
    let entry = entry.trim();
    let (text, start) = syntax::command(entry)?;
    let s = entry[..start + text.len()].trim_end_matches([' ', '\t', '\n', '&', '|']);
    let (start, end) = match context(s) {
        Ctx::Argument { start, words, file } if file && s[start..].starts_with('&') => {
            *words.last()?
        }
        Ctx::Command(start) | Ctx::Argument { start, .. } => (start, s.len()),
        _ => return None,
    };
    Some(&s[start..end]).filter(|w| !w.is_empty())
}

/// A word as written, without its quotes and backslashes.
fn unquote(word: &str) -> String {
    let mut text = String::new();
    let mut chars = word.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' | '"' => {}
            '\\' => text.extend(chars.next()),
            c => text.push(c),
        }
    }
    text
}

/// A word as it must be typed: a `\` before each character that would end or change it.
fn escape(word: &str) -> String {
    let mut value = String::new();
    for c in word.chars() {
        if c.is_whitespace() || "'\"\\|&;<>()*?[]$@#".contains(c) {
            value.push('\\');
        }
        value.push(c);
    }
    value
}

/// Which paths `files` lists: all, folders, or folders and programs (a command typed as a path).
#[derive(Clone, Copy)]
enum Kind {
    All,
    Dirs,
    Programs,
}

fn executable(m: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    m.is_file() && m.permissions().mode() & 0o111 != 0
}

/// Paths starting with `word` (unquoted first), escaped for the shell; directories end with `/`.
/// The menu shows their names, colored like `ls` does (`LS_COLORS`).
fn files(word: &str, kind: Kind) -> Vec<Suggestion> {
    let path = unquote(word);
    let (dir, prefix) = path.split_at(path.rfind('/').map_or(0, |i| i + 1));
    let home = std::env::var("HOME").unwrap_or_default();
    let real = match dir.strip_prefix('~') {
        Some(rest) if rest.starts_with('/') => format!("{home}{rest}"),
        _ => dir.to_string(),
    };
    let Ok(entries) = std::fs::read_dir(if real.is_empty() { "." } else { &real }) else {
        return Vec::new();
    };
    let mut cache = COLORS.lock().unwrap_or_else(|e| e.into_inner());
    let text = std::env::var_os("LS_COLORS");
    let (_, colors) = match cache.take() {
        Some(kept) if kept.0 == text => cache.insert(kept),
        _ => {
            let parsed = text.as_ref().and_then(|t| t.to_str());
            let parsed = parsed.map(LsColors::from_string).unwrap_or_default();
            cache.insert((text, parsed))
        }
    };
    let mut found = Vec::new();
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !name.starts_with(prefix) {
            continue;
        }
        let meta = std::fs::metadata(e.path()).ok();
        let is_dir = meta.as_ref().is_some_and(|m| m.is_dir());
        let keep = match kind {
            Kind::All => true,
            Kind::Dirs => is_dir,
            Kind::Programs => is_dir || meta.as_ref().is_some_and(executable),
        };
        if !keep {
            continue;
        }
        let slash = if is_dir { "/" } else { "" };
        found.push(Suggestion {
            value: escape(&format!("{dir}{name}")) + slash,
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

/// `LS_COLORS` parsed, with the text it was parsed from: parsed again only when that changes, as
/// readline does.
static COLORS: Mutex<Option<(Option<OsString>, LsColors)>> = Mutex::new(None);

/// Sorted, without duplicates, escaped for the shell; the menu shows them as they are.
fn suggestions(mut names: Vec<String>) -> Vec<Suggestion> {
    names.sort();
    names.dedup();
    names
        .into_iter()
        .map(|name| Suggestion {
            value: escape(&name),
            display_override: Some(name),
            ..Default::default()
        })
        .collect()
}

/// Builtins and executables on PATH starting with `prefix`.
fn commands(prefix: &str) -> Vec<String> {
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
            if name.starts_with(prefix) && std::fs::metadata(e.path()).is_ok_and(|m| executable(&m))
            {
                names.push(name);
            }
        }
    }
    names
}

/// The names the session defined (`__main__`'s), without those starting with `_`: for a bare `@`.
fn own_names() -> Vec<String> {
    Python::attach(|py| {
        let names: Vec<String> = py
            .import("__main__")
            .and_then(|m| m.dict().keys().extract())
            .unwrap_or_default();
        names.into_iter().filter(|n| !n.starts_with('_')).collect()
    })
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
        std::fs::write(dir.join("run"), "").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.join("run"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let shown = |kind| -> Vec<String> {
            let found = files(&format!("{}/", dir.display()), kind);
            found
                .iter()
                .map(|s| s.display_value().to_string())
                .collect()
        };
        // Folders, and also programs for a command typed as a path (`./run`).
        assert_eq!(shown(Kind::Dirs), ["my dir/"]);
        assert_eq!(shown(Kind::Programs), ["my dir/", "run"]);
        let found = files(&format!("{}/", dir.display()), Kind::All);
        let _ = std::fs::remove_dir_all(&dir);
        let shown: Vec<_> = found.iter().map(|s| s.display_value()).collect();
        assert_eq!(shown, [".hidden", "my dir/", "my file", "run"]);
        assert!(found[1].value.ends_with("/my\\ dir/"), "{}", found[1].value);
        assert!(found[1].style.is_some(), "directories are colored");
    }

    #[test]
    fn completion_context() {
        let kind = |s: &str| match context(s) {
            Ctx::Nothing => "nothing".to_string(),
            Ctx::Python => "python".to_string(),
            Ctx::Command(start) => format!("command:{}", &s[start..]),
            Ctx::Argument { start, words, file } => {
                let words: Vec<&str> = words.iter().map(|&(a, b)| &s[a..b]).collect();
                let file = if file { " (file)" } else { "" };
                format!("argument:{} {words:?}{file}", &s[start..])
            }
        };
        assert_eq!(kind("pri"), "python");
        assert_eq!(kind("$ht"), "command:ht");
        assert_eq!(kind("x = $(gi"), "command:gi");
        assert_eq!(kind("$(git sta"), "argument:sta [\"git\"]");
        assert_eq!(kind("if $?gi"), "command:gi");
        assert_eq!(kind("if $?(gi"), "command:gi");
        assert_eq!(kind("if $?(grep -"), "argument:- [\"grep\"]");
        assert_eq!(kind("$?{HO"), "python");
        assert_eq!(kind("$(git "), "argument: [\"git\"]");
        assert_eq!(kind("$(ls | gr"), "command:gr");
        assert_eq!(kind("$(ls | grep -"), "argument:- [\"grep\"]");
        assert_eq!(kind("$(ls @(os.pa"), "python");
        assert_eq!(kind("$(ls @(f(1)) sr"), "argument:sr [\"ls\", \"@(f(1))\"]");
        assert_eq!(kind("$(ls @(x)y"), "argument:@(x)y [\"ls\"]");
        assert_eq!(kind("$(a $(b c) d"), "argument:d [\"a\", \"$(b c)\"]");
        assert_eq!(kind("$(ls) + le"), "python");
        assert_eq!(kind("'$(ls"), "nothing");
        assert_eq!(kind("x  # $(ls"), "nothing");
        assert_eq!(kind("$(cat \"my fi"), "argument:\"my fi [\"cat\"]");
        assert_eq!(
            kind("$(cat 'a b' my\\ fi"),
            "argument:my\\ fi [\"cat\", \"'a b'\"]"
        );
        assert_eq!(kind("$(\\ls"), "command:\\ls");
        // A redirection's file is completed as a file, and isn't one of the command's words.
        assert_eq!(
            kind("$(git log > ou"),
            "argument:ou [\"git\", \"log\"] (file)"
        );
        assert_eq!(
            kind("$(git log >ou"),
            "argument:ou [\"git\", \"log\"] (file)"
        );
        assert_eq!(kind("$(git log >> "), "argument: [\"git\", \"log\"] (file)");
        assert_eq!(kind("$(git log 2> "), "argument: [\"git\", \"log\"] (file)");
        assert_eq!(
            kind("$(git log > o.txt --st"),
            "argument:--st [\"git\", \"log\"]"
        );
        assert_eq!(
            kind("$(git log 2>&1 --st"),
            "argument:--st [\"git\", \"log\"]"
        );
        assert_eq!(
            kind("$(git log <<< @x --st"),
            "argument:--st [\"git\", \"log\"]"
        );
        assert_eq!(kind("$(echo 2 > o"), "argument:o [\"echo\", \"2\"] (file)");
        assert_eq!(kind("$(echo a2>o "), "argument: [\"echo\", \"a2\"]");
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
            ("$(ls @(names))", Some("@(names)")),
            ("$(echo $(date))", Some("$(date)")),
            ("$(cat a | grep b)", Some("b")),
            ("$(ls); $(echo hi)", Some("hi")),
            ("$(sleep 5 &)", Some("5")),
            ("$(tail -f log |)", Some("log")),
            ("$(ls > out.txt)", Some("out.txt")),
            ("$(make all 2>&1)", Some("all")),
            ("$(ls\n  -la)", Some("-la")),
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
    fn quoting() {
        assert_eq!(unquote("'a b'c\\ d\"e\""), "a bc de");
        assert_eq!(escape("my branch$"), "my\\ branch\\$");
        assert_eq!(unquote(&escape("a'b c")), "a'b c");
    }

    #[test]
    fn prsh_options_are_in_its_usage() {
        let usage: Vec<&str> = crate::USAGE
            .split_whitespace()
            .map(|w| w.trim_matches(['[', ']', ',']))
            .collect();
        for o in crate::OPTIONS {
            assert!(usage.contains(&o), "{o} is not in the usage");
        }
    }
}
