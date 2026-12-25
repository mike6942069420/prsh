//! Tab completion: Python names, commands, files, prsh's own commands, and the completion files of
//! other programs (`<command>.prsh`, defining `complete(words)`).

use crate::compile;
use crate::run::{self, lock};
use crate::syntax::{self, Cursor};
use lscolors::LsColors;
use pyo3::exceptions::{PyKeyboardInterrupt, PyNameError};
use pyo3::prelude::*;
use pyo3::types::PyDict;
use reedline::{Completer, Span, Suggestion};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::{LazyLock, Mutex, OnceLock};

/// Cleared by `--no-completions`: completion files are never looked for.
pub static FILES: AtomicBool = AtomicBool::new(true);

/// Where errors of completion files go: printed above the line being edited.
pub static ERRORS: OnceLock<SyncSender<String>> = OnceLock::new();

/// The completion files loaded so far (`None`: none, or it failed), and those whose error showed.
#[derive(Default)]
struct Files {
    loaded: HashMap<String, Option<Py<PyAny>>>,
    reported: HashSet<String>,
}

static LOADED: LazyLock<Mutex<Files>> = LazyLock::new(Default::default);

pub struct Shell;

impl Completer for Shell {
    fn complete(&mut self, line: &str, pos: usize) -> reedline::CompletionResult {
        let before = &line[..pos];
        let cursor = syntax::cursor(before);
        let shell = cursor != Cursor::Python;
        let (start, mut found) = match cursor {
            Cursor::Nothing => (pos, Vec::new()),
            Cursor::Python => python_names(before),
            // `@name`: a Python name (only a name: `@x.y` is x's value, then `.y`), or a bare `@`:
            // the session's own names.
            Cursor::Word { start, .. }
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
            Cursor::Word { start, words, file } => {
                let word = words.last().map_or("", |w| w);
                let found = if file {
                    Found::Files(Kind::All)
                } else {
                    completing(|| completions(&words))
                };
                let found = match found {
                    Found::Files(kind) => files(word, kind),
                    Found::Words(mut found) => {
                        found.retain(|w| w.starts_with(word));
                        suggestions(found)
                    }
                };
                (start, found)
            }
        };
        for s in &mut found {
            s.span = Span::new(start, pos);
            // As in bash: a command, file or word is followed by a space once taken, unless more
            // is expected after it: a directory's `/`, an option's `=`, a host's `:` (scp).
            s.append_whitespace = shell && !s.value.ends_with(['/', '=', ':']);
            // A file's name may hold a color or a new line, not for the terminal to obey.
            s.display_override = Some(s.display_value().replace(char::is_control, "?"));
        }
        reedline::CompletionResult::fresh(found)
    }
}

/// What completes the last of `words`.
enum Found {
    Files(Kind),
    Words(Vec<String>),
}

/// Runs what may call completion files (`completions`). Their commands then leave the terminal to the
/// line editor (`run::COMPLETING`), and Ctrl-C, a key in the editor's raw mode, sends SIGINT again,
/// so it stops a command or a loop that takes too long.
fn completing<T>(f: impl FnOnce() -> T) -> T {
    let mut saved: libc::termios = unsafe { std::mem::zeroed() };
    unsafe { libc::tcgetattr(run::STDIN, &mut saved) };
    let mut modes = saved;
    modes.c_lflag |= libc::ISIG;
    unsafe { libc::tcsetattr(run::STDIN, libc::TCSANOW, &modes) };
    run::COMPLETING.store(true, Ordering::Relaxed);
    let found = f();
    run::COMPLETING.store(false, Ordering::Relaxed);
    unsafe { libc::tcsetattr(run::STDIN, libc::TCSANOW, &saved) };
    // A Ctrl-C that came after the file's last Python line is still pending: drop it here, or it
    // would stop the next command.
    Python::attach(|py| drop(py.check_signals()));
    found
}

/// Completes the last of `words`, a command line: the command for the first word (a name, or the
/// path of a program), then prsh's own commands, or the command's completion file.
fn completions(words: &[String]) -> Found {
    let [first, .., word] = words else {
        return match words.concat() {
            path if path.contains('/') => Found::Files(Kind::Programs),
            name => Found::Words(commands(&name)),
        };
    };
    let name = Path::new(first)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    match name.as_str() {
        "cd" => Found::Files(Kind::Dirs),
        "fg" | "bg" => Found::Words(run::job_ids()),
        // Of the words of `prsh --help`, those that start like this one are its options.
        "prsh" if word.starts_with('-') => {
            let words = crate::USAGE.split([' ', '\n', ',', '[', ']']);
            Found::Words(words.map(String::from).collect())
        }
        _ if !FILES.load(Ordering::Relaxed) => Found::Files(Kind::All),
        _ => Python::attach(|py| from_file(py, &name, words))
            .map_or(Found::Files(Kind::All), Found::Words),
    }
}

/// `prsh_complete(words)`, given to completion files: completes `words` as a command line of its
/// own (`sudo.prsh`: `return prsh_complete(words[1:])`). A list, or `None` for files.
#[pyfunction]
fn prsh_complete(words: Vec<String>) -> Option<Vec<String>> {
    match completions(&words) {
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
    if let Some(f) = lock(&LOADED).loaded.get(name) {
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
    lock(&LOADED).loaded.insert(name.to_string(), kept);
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
    let src = std::fs::read_to_string(path)?;
    let (_, code) = compile(py, &src, path.as_ref(), false)?;
    let ns = PyDict::new(py);
    ns.set_item("__file__", path.as_os_str())?;
    ns.set_item("prsh_complete", wrap_pyfunction!(prsh_complete, py)?)?;
    py.import("builtins")?.call_method1("exec", (code, &ns))?;
    match ns.get_item("complete")? {
        Some(f) => Ok(f.unbind()),
        None => Err(PyNameError::new_err(format!(
            "{} defines no complete(words)",
            path.display()
        ))),
    }
}

/// Shows an error of `name`'s completion file, once per session, above the line being edited.
fn report_once(py: Python, name: &str, e: PyErr) {
    if !lock(&LOADED).reported.insert(name.to_string()) {
        return;
    }
    let text = py
        .import("traceback")
        .and_then(|t| t.call_method1("format_exception", (e.value(py),)))
        .and_then(|lines| lines.extract::<Vec<String>>())
        .map_or_else(|_| e.to_string(), |lines| lines.concat());
    if let Some(errors) = ERRORS.get() {
        let _ = errors.try_send(text.trim_end().to_string());
    }
}

/// A word as it must be typed: a `\` before each character that would end or change it.
fn escape(word: &str) -> String {
    let mut value = String::new();
    for c in word.chars() {
        match c {
            '\n' => value.push_str("'\n'"), // after a `\`, it only continues the line
            _ if c.is_whitespace() || "'\"\\|&;<>()*?[]$@#".contains(c) => value.extend(['\\', c]),
            _ => value.push(c),
        }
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

/// Paths starting with `path`, escaped for the shell. Directories end with `/`. The menu shows
/// their names, colored like `ls` does (`LS_COLORS`).
fn files(path: &str, kind: Kind) -> Vec<Suggestion> {
    let (dir, prefix) = path.split_at(path.rfind('/').map_or(0, |i| i + 1));
    let home = std::env::var("HOME").unwrap_or_default();
    let real = match dir.strip_prefix("~/") {
        Some(rest) => format!("{home}/{rest}"),
        None => dir.to_string(),
    };
    let Ok(entries) = std::fs::read_dir(if real.is_empty() { "." } else { &real }) else {
        return Vec::new();
    };
    let colors = LsColors::from_env().unwrap_or_default();
    let mut found = Vec::new();
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        // `~` alone would be the home directory.
        let dir = if dir.is_empty() && name == "~" {
            "./"
        } else {
            dir
        };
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

/// Sorted, without duplicates, escaped for the shell. The menu shows them as they are.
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
    let mut names: Vec<String> = run::BUILTINS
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
    if word.is_empty() || word.starts_with('.') {
        return (before.len(), Vec::new());
    }
    let (object, name) = word.rsplit_once('.').unwrap_or(("", word));
    let names = Python::attach(|py| -> PyResult<Vec<String>> {
        let globals = py.import("__main__")?.dict();
        let builtins = py.import("builtins")?;
        if !object.is_empty() {
            let object = builtins.call_method1("eval", (object, globals))?; // `os.path`: only names
            return object.dir()?.extract();
        }
        let mut names: Vec<String> = globals.keys().extract()?;
        let keywords = py.import("keyword")?.getattr("kwlist")?;
        for more in [builtins.dir()?, keywords.cast_into()?] {
            names.extend(more.extract::<Vec<String>>()?);
        }
        Ok(names)
    });
    let mut names = names.unwrap_or_default();
    names.retain(|n| n.starts_with(name) && (!name.is_empty() || !n.starts_with('_')));
    (before.len() - name.len(), suggestions(names))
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

    /// What Tab types for a name is read as that name, whatever is in it.
    #[test]
    fn escaping() {
        assert_eq!(escape("my branch$"), "my\\ branch\\$");
        for c in (1..128).map(|c| char::from(c as u8)).chain(['é', '\u{a0}']) {
            let name = format!("{c}a{c}");
            let Cursor::Word { words, .. } = syntax::cursor(&format!("$({}", escape(&name))) else {
                panic!("{name:?}");
            };
            assert_eq!(words, [name]);
        }
    }
}
