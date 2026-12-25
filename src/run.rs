//! Runtime of shell blocks: `__prsh_sh__`, `__prsh_env__`, builtins and job control.

use crate::syntax::{
    self, BACKGROUND, CAPTURE, Part, REDIRECTIONS, RUN, RedirKind, STATUS, STREAM, Word,
};
use crate::why;
use pyo3::exceptions::{
    PyAttributeError, PyKeyboardInterrupt, PySyntaxError, PySystemExit, PyTypeError, PyValueError,
};
use pyo3::prelude::*;
use pyo3::types::{PyBool, PyBytes, PyString, PyTuple};
use std::ffi::{CStr, CString, OsStr, OsString};
use std::fs::File;
use std::io::ErrorKind::{NotADirectory, NotFound, PermissionDenied};
use std::io::{self, BufRead, BufReader, PipeReader, Seek, Write};
use std::os::fd::{AsFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::thread;

pyo3::create_exception!(builtins, ShellError, pyo3::exceptions::PyException);

/// Script arguments: `${0}`, `${1}`, ...
pub static ARGV: OnceLock<Vec<OsString>> = OnceLock::new();

/// `-x`: each command is printed to stderr before it runs.
pub static TRACE: AtomicBool = AtomicBool::new(false);

/// Set while Tab runs a completion file. Its commands then leave the terminal to the line editor:
/// no process group of their own and no terminal modes restored (the editor's raw mode stays), no
/// input from it, no error messages or `-x` lines on it.
pub static COMPLETING: AtomicBool = AtomicBool::new(false);

/// Set when the shell is interactive and owns the terminal: enables job control.
static TERM: OnceLock<Term> = OnceLock::new();

pub const STDIN: i32 = libc::STDIN_FILENO;

struct Term {
    pgid: i32,
    /// The process group that had it before.
    before: i32,
    /// The settings that commands start with.
    modes: Mutex<libc::termios>,
}

/// A process of a job.
struct Child {
    pid: i32,
    /// For errors.
    args: Vec<OsString>,
    /// Once it has ended and been collected.
    status: Option<i32>,
}

/// A pipeline.
struct Job {
    /// Its number for `fg`, `bg` and `jobs`, or 0 without job control.
    id: usize,
    /// The terminal, with job control.
    term: Option<&'static Term>,
    pgid: i32,
    /// Each process leads a session of its own, without a terminal: a stream at the prompt.
    sessions: bool,
    text: String,
    children: Vec<Child>,
}

impl Job {
    /// Collects the statuses of its processes that ended, without waiting. Returns whether all
    /// have.
    fn poll(&mut self) -> bool {
        for c in &mut self.children {
            let mut st = 127 << 8; // unless something else took it, such as `os.wait()`
            if c.status.is_none() && unsafe { libc::waitpid(c.pid, &mut st, libc::WNOHANG) } != 0 {
                c.status = Some(st);
            }
        }
        self.children.iter().all(|c| c.status.is_some())
    }

    /// Whether one of its processes is stopped: by Ctrl-Z, or by reading the terminal in the
    /// background.
    fn stopped(&self) -> bool {
        let flags = libc::WSTOPPED | libc::WNOHANG | libc::WNOWAIT;
        self.children.iter().any(|c| {
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            c.status.is_none()
                && unsafe { libc::waitid(libc::P_PID, c.pid as u32, &mut info, flags) } == 0
                && info.si_code == libc::CLD_STOPPED
        })
    }

    /// Its first command that failed: which one, how, and the exit code for that. One that died of
    /// SIGPIPE didn't: its reader stopped reading (`yes | head`).
    fn failure(&self) -> Option<(&Child, String, i32)> {
        self.children.iter().find_map(|c| {
            let status = c.status.unwrap_or(0);
            let (code, signal) = (libc::WEXITSTATUS(status), libc::WTERMSIG(status));
            if libc::WIFSIGNALED(status) && signal != libc::SIGPIPE {
                let name = unsafe { CStr::from_ptr(libc::strsignal(signal)) }.to_string_lossy();
                let how = format!("was killed by signal {signal} ({name})");
                Some((c, how, 128 + signal))
            } else if libc::WIFEXITED(status) && code != 0 {
                Some((c, format!("exited with status {code}"), code))
            } else {
                None
            }
        })
    }

    /// Its last process, as bash's `$!`.
    fn pid(&self) -> i32 {
        self.children.last().map_or(0, |c| c.pid)
    }

    /// SIGTERM, and SIGCONT in case it's stopped, to its processes that haven't ended (a pid
    /// whose status isn't collected yet is still its process's). Under job control, to their
    /// process group, so also to what they started, as Ctrl-C would.
    fn terminate(&self) {
        let left = self.children.iter().filter(|c| c.status.is_none());
        let mut targets: Vec<i32> = left
            .map(|c| if self.sessions { -c.pid } else { c.pid })
            .collect();
        if self.pgid > 0 && !targets.is_empty() {
            targets = vec![-self.pgid];
        }
        for t in targets {
            unsafe {
                libc::kill(t, libc::SIGTERM);
                libc::kill(t, libc::SIGCONT);
            }
        }
    }
}

/// A job, shared by the table and the Python value of `$(cmd &)`.
type Shared = Arc<Mutex<Job>>;

/// The pipelines that didn't finish in the foreground: in the background, or stopped by Ctrl-Z.
/// Those without a number (scripts, completion files) are only kept to be collected once they
/// end, so they don't stay as zombies.
static JOBS: Mutex<Vec<Shared>> = Mutex::new(Vec::new());

pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Collects the statuses of the jobs' processes that ended, without waiting. Only their pids:
/// waiting for any child could take the status another thread, or Python's `subprocess`, is
/// waiting for. A finished job is then dropped, a numbered one once `report` (the prompt, `jobs`)
/// has said how it ended. The value of `$(cmd &)` holds its job, statuses included.
pub fn reap_jobs(report: bool) {
    lock(&JOBS).retain(|shared| {
        let mut job = lock(shared);
        let done = job.poll();
        if done && report && job.id > 0 {
            let how = job.failure().map_or("done".into(), |(_, how, _)| how);
            println!("[{}] {how}  {}", job.id, job.text);
        }
        !done || (job.id > 0 && !report)
    });
}

/// Puts a job in the table, with a number if it has none and the shell has job control.
fn add_job(shared: Shared) -> usize {
    let mut jobs = lock(&JOBS);
    let mut job = lock(&shared);
    if job.id == 0 && job.term.is_some() {
        job.id = jobs.iter().map(|j| lock(j).id).max().unwrap_or(0) + 1;
    }
    let id = job.id;
    drop(job);
    jobs.push(shared);
    id
}

/// What `$(cmd &)` gives: its job, to wait for or stop.
#[pyclass(name = "Job", frozen)]
pub struct Handle(Shared);

#[pymethods]
impl Handle {
    /// The pid of its last command, as bash's `$!`.
    #[getter]
    fn pid(&self) -> i32 {
        lock(&self.0).pid()
    }

    /// Whether one of its commands hasn't ended (also when stopped).
    #[getter]
    fn running(&self) -> bool {
        !lock(&self.0).poll()
    }

    /// Waits for it to end, and raises as `$(...)` does if it failed. Ctrl-C stops the wait.
    fn wait(&self, py: Python) -> PyResult<()> {
        wait_background(py, &self.0)?;
        check(py, &lock(&self.0), None)
    }

    /// Ends it, without waiting.
    fn kill(&self) {
        lock(&self.0).terminate();
    }

    /// `[1] 4242` at the prompt, as bash shows a job it starts.
    fn __repr__(&self) -> String {
        let job = lock(&self.0);
        match job.id {
            0 => format!("<job {}>", job.pid()),
            id => format!("[{id}] {}", job.pid()),
        }
    }
}

/// What `$(cmd |)` gives: the lines of its output, as they come.
#[pyclass(name = "Lines")]
pub struct Lines {
    job: Shared,
    /// The output, until its end.
    out: Option<BufReader<PipeReader>>,
}

#[pymethods]
impl Lines {
    fn __iter__(slf: PyRef<'_, Self>) -> PyRef<'_, Self> {
        slf
    }

    /// The next line, without its `\n` or `\r\n`. At the end, waits for the command, and raises
    /// as `$(...)` does if it failed. Ctrl-C stops the read or the wait.
    fn __next__(&mut self, py: Python) -> PyResult<Option<Py<PyAny>>> {
        let Some(out) = &mut self.out else {
            return Ok(None);
        };
        let mut line = read(py, out, Some(b'\n'), None)?;
        if !line.is_empty() {
            if line.pop_if(|b| *b == b'\n').is_some() {
                line.pop_if(|b| *b == b'\r');
            }
            let line = OsString::from_vec(line);
            return Ok(Some(line.into_pyobject(py)?.into_any().unbind()));
        }
        // Kept until it has ended: after a Ctrl-C here, the next call waits again.
        wait_background(py, &self.job)?;
        self.out = None;
        check(py, &lock(&self.job), None)?;
        Ok(None)
    }
}

/// Reads up to `end`, included, or to the end of the output. After a signal, `read_until` and
/// `read_to_end` would read again: here Ctrl-C stops it, once `job`, if any, has ended (it got the
/// Ctrl-C too, and what it still writes is part of how it ends).
fn read(
    py: Python,
    out: &mut BufReader<PipeReader>,
    end: Option<u8>,
    job: Option<&Mutex<Job>>,
) -> PyResult<Vec<u8>> {
    let mut text = Vec::new();
    loop {
        let read: io::Result<()> = py.detach(|| {
            loop {
                let buf = out.fill_buf()?;
                let last = end.and_then(|end| buf.iter().position(|&b| b == end));
                let n = last.map_or(buf.len(), |k| k + 1);
                text.try_reserve(n)?;
                text.extend_from_slice(&buf[..n]);
                out.consume(n);
                if n == 0 || last.is_some() {
                    return Ok(());
                }
            }
        });
        match read {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                if job.is_none_or(|job| lock(job).poll()) {
                    py.check_signals()?;
                }
            }
            read => return Ok(read.map(|()| text)?),
        }
    }
}

impl Drop for Lines {
    /// Its value is gone before the end (`break`, an exception, `del`): ends the command and
    /// waits for it, so it never outlives its loop. Python can't raise here: on Ctrl-C the wait
    /// just stops, Python raises `KeyboardInterrupt` right after, and the job is collected later.
    fn drop(&mut self) {
        self.out = None; // first: one that ignores SIGTERM ends at its next write
        if lock(&self.job).poll() {
            return;
        }
        lock(&self.job).terminate();
        let waited = Python::attach(|py| py.detach(|| wait_job(&self.job, Wait::Background)));
        if let Waited::Interrupted = waited {
            lock(&JOBS).push(self.job.clone()); // without a number: nothing shows it
        }
    }
}

pub const BUILTINS: [&str; 5] = ["cd", "exit", "jobs", "fg", "bg"];

/// Writes out what Python's `sys.stdout` and `sys.stderr` hold in their buffers, unless they are
/// closed or `None`. Fails when nothing reads it any more, or on Ctrl-C when its reader is slow.
pub fn flush_python(py: Python) -> PyResult<()> {
    let sys = py.import("sys")?;
    for stream in ["stdout", "stderr"] {
        if let Err(e) = sys.getattr(stream).and_then(|s| s.call_method0("flush"))
            && !e.is_instance_of::<PyValueError>(py)
            && !e.is_instance_of::<PyAttributeError>(py)
        {
            return Err(e);
        }
    }
    Ok(())
}

/// The terminal, when a command gets job control: in the interactive shell, but not those of a
/// completion file, while Tab runs it, nor those of other threads or of a forked process
/// (`multiprocessing`): the line editor may be reading.
fn job_control() -> Option<&'static Term> {
    let main = |t: &&Term| unsafe { libc::gettid() } == t.pgid;
    TERM.get()
        .filter(|t| main(t) && !COMPLETING.load(Ordering::Relaxed))
}

/// The job numbers, which Tab completes after `fg` and `bg`.
pub fn job_ids() -> Vec<String> {
    lock(&JOBS)
        .iter()
        .map(|j| lock(j).id)
        .filter(|&id| id > 0)
        .map(|id| id.to_string())
        .collect()
}

/// Text for the terminal: a file's name in it may hold control characters, not to be obeyed.
fn shown(text: &str) -> String {
    text.replace(|c: char| c.is_control() && !"\n\t".contains(c), "?")
}

/// Made at once: `new_err` would let go of Python to finish it later, and another thread could then
/// wait, with Python, for a job that is locked here.
fn shell_error(py: Python, msg: String, code: i32, cmd: &[OsString]) -> PyErr {
    let err = py.get_type::<ShellError>().call1((shown(&msg),));
    let err = err.map_or_else(|e| e, PyErr::from_value);
    let v = err.value(py);
    let _ = v.setattr("code", code);
    let _ = v.setattr("cmd", cmd.to_vec());
    let _ = v.setattr("out", py.None());
    err
}

fn simple_error(py: Python, msg: String) -> PyErr {
    shell_error(py, msg, 1, &[])
}

/// Takes the terminal for job control. Called once by the interactive shell.
pub fn init_job_control() {
    unsafe {
        // Wait until we are in the foreground. Nothing stops us if nothing could resume us (what
        // started us has ended): give up then.
        let mut tries = 0..16;
        let before = loop {
            let pg = libc::getpgrp();
            match libc::tcgetpgrp(STDIN) {
                -1 => return, // not our controlling terminal (`setsid prsh`), or it's gone
                front if front == pg => break pg,
                _ if tries.next().is_none() => return,
                _ => libc::kill(-pg, libc::SIGTTIN),
            };
        };
        for s in [libc::SIGTSTP, libc::SIGTTIN, libc::SIGTTOU, libc::SIGQUIT] {
            libc::signal(s, libc::SIG_IGN);
        }
        let pid = libc::getpid();
        libc::setpgid(pid, pid); // fails harmlessly if we are a session leader
        let pgid = libc::getpgrp();
        libc::tcsetpgrp(STDIN, pgid);
        let mut modes: libc::termios = std::mem::zeroed();
        libc::tcgetattr(STDIN, &mut modes);
        let modes = Mutex::new(modes);
        let _ = TERM.set(Term {
            pgid,
            before,
            modes,
        });
    }
}

/// Gives the terminal back, as prsh ends: what started it may read it next.
pub fn leave_terminal() {
    if let Some(t) = job_control() {
        unsafe { libc::tcsetpgrp(STDIN, t.before) };
    }
}

fn env_get(name: &str) -> Option<OsString> {
    if name.bytes().all(|c| c.is_ascii_digit()) {
        let n: usize = name.parse().ok()?;
        return ARGV.get()?.get(n).cloned();
    }
    std::env::var_os(name)
}

fn home(py: Python) -> PyResult<OsString> {
    std::env::var_os("HOME").ok_or_else(|| simple_error(py, "HOME is not set".into()))
}

/// Sets (or with `None` removes) an environment variable through `os.environ`, so Python's
/// view stays in sync with the real environment.
fn env_set(py: Python, name: &str, value: &Bound<PyAny>) -> PyResult<()> {
    let environ = py.import("os")?.getattr("environ")?;
    if value.is_none() {
        environ.call_method1("pop", (name, py.None()))?;
    } else {
        environ.set_item(name, to_os(value)?)?;
    }
    Ok(())
}

/// `__prsh_env__`: environment variables (`${NAME}`) and script arguments (`${1}`).
#[pyclass(name = "Environment")]
pub struct Env;

#[pymethods]
impl Env {
    fn __getitem__(&self, name: &str) -> Option<OsString> {
        env_get(name)
    }

    fn __setitem__(&self, py: Python, name: &str, value: &Bound<PyAny>) -> PyResult<()> {
        if name.bytes().all(|c| c.is_ascii_digit()) {
            return Err(PyTypeError::new_err("script arguments are read-only"));
        }
        env_set(py, name, value)
    }
}

// -------------------------------------------------------------------- expansion

/// Whether it gives one argument per element: anything a `for` loops over, except text.
fn is_list(v: &Bound<PyAny>) -> bool {
    !v.is_instance_of::<PyString>()
        && !v.is_instance_of::<PyBytes>()
        && unsafe { (*v.get_type_ptr()).tp_iter }.is_some()
}

fn to_os(v: &Bound<PyAny>) -> PyResult<OsString> {
    if v.is_none() {
        Err(PyTypeError::new_err("None can't be used in a command"))
    } else if v.is_instance_of::<PyString>() {
        v.extract()
    } else if let Ok(b) = v.cast::<PyBytes>() {
        Ok(OsString::from_vec(b.as_bytes().to_vec()))
    } else if is_list(v) {
        Err(PyTypeError::new_err(
            "a list isn't text: in a command, it must be a whole word (@x, not text@(x))",
        ))
    } else {
        v.str()?.extract()
    }
}

/// Expands one word into zero or more arguments. Without `globs`, `*` and the like are only text.
fn expand(
    py: Python,
    word: &Word,
    slots: &Bound<PyTuple>,
    globs: bool,
    out: &mut Vec<OsString>,
) -> PyResult<()> {
    if let [Part::Slot(i)] = word.parts.as_slice() {
        let v = slots.get_item(*i)?;
        if is_list(&v) {
            for item in v.try_iter()? {
                out.push(to_os(&item?)?);
            }
        } else {
            out.push(to_os(&v)?);
        }
        return Ok(());
    }
    // The word as a pattern: `\` goes before the special characters that are only text.
    let mut pattern = Vec::new();
    let add = |pattern: &mut Vec<u8>, text: &OsStr| {
        let set = pattern.contains(&b'['); // where `-`, `!` and `^` are special too
        for &b in text.as_bytes() {
            if b"*?[]\\".contains(&b) || set && b"-!^".contains(&b) {
                pattern.push(b'\\');
            }
            pattern.push(b);
        }
    };
    for (k, part) in word.parts.iter().enumerate() {
        match part {
            Part::Lit(t, quoted) => {
                let mut t = t.as_str();
                let alone = word.parts.len() == 1;
                if k == 0 && !quoted && (t == "~" && alone || t.starts_with("~/")) {
                    add(&mut pattern, &home(py)?);
                    t = &t[1..];
                }
                if *quoted || !globs {
                    add(&mut pattern, OsStr::new(t));
                } else {
                    pattern.extend_from_slice(t.as_bytes());
                }
            }
            Part::Slot(i) => add(&mut pattern, &to_os(&slots.get_item(*i)?)?),
            Part::Env(name) => {
                let v = env_get(name)
                    .ok_or_else(|| simple_error(py, format!("${{{name}}} is not set")))?;
                add(&mut pattern, &v);
            }
        }
    }
    if let Some(text) = literal(&pattern) {
        out.push(OsString::from_vec(text));
        return Ok(());
    }
    let before = out.len();
    glob(py, b"", &pattern, out)?;
    if out.len() == before {
        let pattern = String::from_utf8_lossy(&pattern);
        return Err(simple_error(py, format!("no match for {pattern}")));
    }
    out[before..].sort();
    Ok(())
}

/// The text of a pattern without special characters, or `None` if it has some.
fn literal(pattern: &[u8]) -> Option<Vec<u8>> {
    let mut text = Vec::with_capacity(pattern.len());
    let mut bytes = pattern.iter();
    while let Some(&b) = bytes.next() {
        match b {
            b'*' | b'?' => return None,
            b'[' if set_len(bytes.as_slice()).is_some() => return None,
            b'\\' => text.extend(bytes.next()),
            _ => text.push(b),
        }
    }
    Some(text)
}

/// The length of a `[...]`, given after its `[`, if it ends before the next `/`.
fn set_len(set: &[u8]) -> Option<usize> {
    let first = usize::from(matches!(set.first(), Some(b'!' | b'^')));
    let mut i = first; // a `]` there is one of the characters
    loop {
        i += match (set.get(i)?, set.get(i + 1)) {
            (b'/', _) => return None,
            (b']', _) if i > first => return Some(i + 1),
            (b'\\', _) => 2,
            // A class, as in `[[:digit:]]`.
            (b'[', Some(&c @ (b':' | b'.' | b'='))) => {
                let name = set[i + 2..].windows(2).position(|w| w == [c, b']']);
                name.map_or(1, |len| len + 4)
            }
            _ => 1,
        };
    }
}

/// The length of the first character of `text`: a byte, with those that continue it in UTF-8.
fn width(text: &[u8]) -> usize {
    match text {
        [0xC0..=0xFF, rest @ ..] => 1 + rest.iter().take_while(|&&b| b & 0xC0 == 0x80).count(),
        _ => text.len().min(1),
    }
}

/// Whether a name matches a pattern. By characters: libc's `fnmatch` takes `é` for `??`.
fn matches(mut pattern: &[u8], mut name: &[u8]) -> bool {
    let mut star = None; // after the last `*`: the pattern, and the name from where it stops
    loop {
        let (c, left) = name.split_at(width(name));
        // The pattern after what matches `c`.
        let next = match pattern {
            [] if c.is_empty() => return true,
            [b'*', next @ ..] => {
                star = Some((next, name));
                pattern = next;
                continue;
            }
            [b'?', next @ ..] => Some(next),
            [b'[', set @ ..] if let Some(len) = set_len(set) => {
                let (set, next) = pattern.split_at(1 + len);
                let [set, c] = [set, c].map(|text| CString::new(text).unwrap_or_default());
                let fits = unsafe { libc::fnmatch(set.as_ptr(), c.as_ptr(), 0) } == 0;
                fits.then_some(next)
            }
            [b'\\', text @ ..] | text => text.strip_prefix(c),
        };
        (pattern, name) = match (next, star) {
            (Some(next), _) if !c.is_empty() => (next, left),
            // The last `*` takes one character more.
            (_, Some((next, from))) if !from.is_empty() => {
                let from = &from[width(from)..];
                star = Some((next, from));
                (next, from)
            }
            _ => return false,
        };
    }
}

/// Adds the paths that match, unsorted. `base` is the part already matched, kept as it was written
/// (`./`, `../`), since a command sees the difference. `**` is any number of folders, but not
/// hidden ones, nor links, which may lead anywhere, also back here.
fn glob(py: Python, base: &[u8], pattern: &[u8], out: &mut Vec<OsString>) -> PyResult<()> {
    py.check_signals()?; // Ctrl-C stops a long search
    let mut names = pattern;
    while let Some(rest) = names.strip_prefix(b"**/") {
        names = rest;
    }
    let exists = |path: &[u8]| std::fs::symlink_metadata(OsStr::from_bytes(path)).is_ok();
    if let b"" | b"**" = names {
        // At the end: the folder itself, then all that it holds, or the folders for `**/`.
        if !base.is_empty() && exists(base) {
            out.push(OsString::from_vec(base.to_vec()));
        }
        let inside: &[u8] = if names.is_empty() { b"**/*/" } else { b"**/*" };
        return glob(py, base, inside, out);
    }
    let deep = names.len() < pattern.len();
    let end = names.iter().position(|&b| b == b'/');
    let (name, rest) = names.split_at(end.unwrap_or(names.len()));
    let (slash, rest) = rest.split_at(rest.len().min(1));
    let go_on = |path: Vec<u8>, out: &mut Vec<OsString>| {
        if !rest.is_empty() {
            return glob(py, &path, rest, out);
        }
        out.push(OsString::from_vec(path));
        Ok(())
    };
    let text = literal(name);
    if let Some(name) = &text {
        let path = [base, name, slash].concat();
        if !rest.is_empty() || exists(&path) {
            go_on(path, out)?;
        }
        if !deep {
            return Ok(());
        }
    }
    let dir = OsStr::from_bytes(if base.is_empty() { b"." } else { base });
    let fail = |e: io::Error| simple_error(py, format!("{}: {}", dir.display(), why(&e)));
    let entries = match py.detach(|| std::fs::read_dir(dir)) {
        // Not a folder, or a private one: nothing in it matches.
        Err(e) if [NotFound, NotADirectory, PermissionDenied].contains(&e.kind()) => return Ok(()),
        entries => entries.map_err(fail)?,
    };
    for e in entries {
        let e = e.map_err(fail)?;
        let Ok(kind) = e.file_type() else { continue };
        let entry = e.file_name().into_vec();
        let hidden = entry.starts_with(b".");
        let path = |end| [base, &entry, end].concat();
        let folder = || kind.is_dir() || kind.is_symlink() && e.path().is_dir();
        if text.is_none()
            && (!hidden || name.starts_with(b"."))
            && matches(name, &entry)
            && (slash.is_empty() || folder())
        {
            go_on(path(slash), out)?;
        }
        if deep && kind.is_dir() && !hidden {
            glob(py, &path(b"/"), pattern, out)?;
        }
    }
    Ok(())
}

// -------------------------------------------------------------------- execution

struct Proc {
    args: Vec<OsString>,
    redirs: Vec<(RedirKind, OsString)>,
}

/// A pipeline as `-x` shows it: expanded, and quoted so it reads (and pastes) as one `$(...)`.
fn trace(procs: &[Proc], mode: u8) -> String {
    let cmds: Vec<String> = procs
        .iter()
        .map(|p| {
            let mut text = quote(&p.args);
            for (kind, target) in &p.redirs {
                let op = REDIRECTIONS.iter().find(|(_, k)| k == kind);
                text = format!("{text} {}", op.map_or("", |r| r.0));
                if *kind != RedirKind::ErrToOut {
                    text = format!("{text} {}", quote(std::slice::from_ref(target)));
                }
            }
            text
        })
        .collect();
    let end = match mode {
        BACKGROUND => " &",
        STREAM => " |",
        _ => "",
    };
    format!("{}{end}", cmds.join(" | "))
}

/// Arguments as they would be written: each as it is, or in `'...'` if it has anything but letters,
/// digits and `-_./=:,+%`.
fn quote(args: &[OsString]) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_./=:,+%".contains(c);
    let words = args.iter().map(|arg| match arg.to_string_lossy() {
        s if !s.is_empty() && s.chars().all(plain) => s.into_owned(),
        s => format!("'{}'", s.replace('\'', r"'\''")),
    });
    words.collect::<Vec<_>>().join(" ")
}

/// `__prsh_sh__(mode, text, *slots)`: what every `$word` and `$(...)` becomes.
#[pyfunction]
#[pyo3(name = "__prsh_sh__", signature = (mode, text, *slots))]
pub fn sh(py: Python, mode: u8, text: &str, slots: &Bound<PyTuple>) -> PyResult<Py<PyAny>> {
    let pipeline = syntax::parse(text).map_err(|e| PySyntaxError::new_err(e.msg))?;
    let mut procs = Vec::new();
    for cmd in &pipeline.cmds {
        let mut args = Vec::new();
        for w in &cmd.words {
            expand(py, w, slots, true, &mut args)?;
        }
        if args.is_empty() {
            return Err(simple_error(py, "empty command".into()));
        }
        let mut redirs = Vec::new();
        for (kind, word) in &cmd.redirs {
            let mut target = Vec::new();
            let globs = *kind != RedirKind::HereStr; // `<<<` gives a text
            expand(py, word, slots, globs, &mut target)?;
            let Ok([target]) = <[OsString; 1]>::try_from(target) else {
                let msg = "a redirection needs exactly one file name";
                return Err(simple_error(py, msg.into()));
            };
            redirs.push((*kind, target));
        }
        procs.push(Proc { args, redirs });
    }

    flush_python(py)?; // keep Python's own output in order with the commands' output
    if TRACE.load(Ordering::Relaxed) && !COMPLETING.load(Ordering::Relaxed) {
        eprintln!("+ {}", shown(&trace(&procs, mode)));
    }

    let builtin_in = |p: &Proc| BUILTINS.into_iter().find(|name| p.args[0] == **name);
    if let Some(name) = procs.iter().find_map(builtin_in) {
        if procs.len() > 1 || !procs[0].redirs.is_empty() || mode == BACKGROUND || mode == STREAM {
            let msg = "can't be used in a pipeline, be redirected, or end with & or |";
            return Err(simple_error(py, format!("{name} {msg}")));
        }
        let out = builtin(py, name, &procs[0].args);
        if mode == CAPTURE {
            let out = out?;
            return Ok(PyString::new(py, out.trim_end_matches('\n'))
                .into_any()
                .unbind());
        }
        let done = out.map(|out| {
            print!("{out}");
            let _ = io::stdout().flush();
        });
        return if mode == STATUS {
            status(py, done)
        } else {
            done.map(|_| py.None())
        };
    }
    execute(py, procs, mode, text)
}

/// Starts the commands, then waits for them, or returns the value of `&` or `|`.
fn execute(py: Python, procs: Vec<Proc>, mode: u8, text: &str) -> PyResult<Py<PyAny>> {
    reap_jobs(false);
    let term = job_control();
    let mut job = Job {
        id: 0,
        term,
        pgid: 0,
        sessions: mode == STREAM && term.is_some(),
        text: text.to_string(),
        children: Vec::new(),
    };
    let last = procs.len() - 1;
    let mut output = None; // the last started command's, when it goes to a pipe
    let started = procs.into_iter().enumerate().try_for_each(|(k, p)| {
        let piped = k < last || mode == CAPTURE || mode == STREAM;
        output = start(py, p, output.take(), piped, mode, &mut job)?;
        PyResult::Ok(())
    });
    // A Ctrl-C that came before they started reached only prsh.
    let started = started.and_then(|()| py.check_signals());
    if started.is_err() {
        job.terminate(); // it, or a command that can't start, ends the others
    }
    let job = Arc::new(Mutex::new(job));
    if mode == BACKGROUND && started.is_ok() {
        add_job(job.clone());
        return Ok(Py::new(py, Handle(job))?.into_any());
    }
    if mode == STREAM && started.is_ok() {
        let out = output.map(BufReader::new);
        return Ok(Py::new(py, Lines { job, out })?.into_any());
    }

    let how = if mode == RUN { Wait::Run } else { Wait::Value };
    let wait = || wait_job(&job, how);
    let (out, waited) = thread::scope(|s| {
        // At the prompt another thread waits, if it can start: this one reads until Ctrl-C, that
        // one looks for Ctrl-Z.
        let prompt = term.filter(|_| output.is_some());
        let thread = prompt.and_then(|_| thread::Builder::new().spawn_scoped(s, wait).ok());
        let pipe = output.map(|pipe| BufReader::with_capacity(1 << 16, pipe));
        let out = pipe.map(|mut pipe| read(py, &mut pipe, None, Some(&job)));
        let waited = py.detach(|| thread.map_or_else(wait, |t| t.join().unwrap()));
        (out.transpose(), waited)
    });
    started?;
    let out = out?.map(|mut v| {
        while v.last() == Some(&b'\n') {
            v.pop();
        }
        OsString::from_vec(v)
    });
    let done = finish(py, job, waited, out.as_deref());
    if mode == STATUS {
        return status(py, done);
    }
    done?;
    Ok(match out {
        Some(o) => o.into_pyobject(py)?.into_any().unbind(),
        None => py.None(),
    })
}

/// Starts one command of the job, which reads `input`, the output of the one before. With `piped`,
/// returns its own. The parent's copies of the pipes are closed on return.
fn start(
    py: Python,
    p: Proc,
    input: Option<PipeReader>,
    piped: bool,
    mode: u8,
    job: &mut Job,
) -> PyResult<Option<PipeReader>> {
    let name = p.args[0].to_string_lossy();
    let fail = |msg: String, code| shell_error(py, msg, code, &p.args);
    let (mut c, output) = command(py, &p, input, piped, mode, job)?;
    let child = c.spawn().or_else(|e| match e.raw_os_error() {
        // Without a `#!` line, a script runs with `sh`, as in other shells: `Command` calls
        // `execvp`, which does that, only when there is a `pre_exec`.
        Some(libc::ENOEXEC) => unsafe { c.pre_exec(|| Ok(())) }.spawn(),
        _ => Err(e),
    });
    let child = child.map_err(|e| match e.kind() {
        NotFound if program_exists(&p.args[0]) => {
            let msg = format!("{name}: the program that runs it (its #! line) is missing");
            fail(msg, 126)
        }
        NotFound => fail(format!("command not found: {name}"), 127),
        _ => fail(format!("{name}: {}", why(&e)), 126),
    })?;
    let pid = child.id() as i32;
    // Not for a stream: its `setsid` fails once it leads a process group.
    if job.term.is_some() && !job.sessions {
        if job.pgid == 0 {
            job.pgid = pid;
        }
        unsafe {
            libc::setpgid(pid, job.pgid);
            if mode != BACKGROUND {
                libc::tcsetpgrp(STDIN, job.pgid);
            }
        }
    }
    job.children.push(Child {
        pid,
        args: p.args,
        status: None,
    });
    Ok(output)
}

/// Whether a command's file is there, at its path or in `PATH`.
fn program_exists(name: &OsStr) -> bool {
    let path = std::env::var_os("PATH").filter(|_| !name.as_bytes().contains(&b'/'));
    // Without folders, `split_paths` gives an empty one: `name` as it is.
    std::env::split_paths(&path.unwrap_or_default()).any(|dir| dir.join(name).is_file())
}

/// A command ready to start (see `start`), with the files of its redirections open.
fn command(
    py: Python,
    p: &Proc,
    input: Option<PipeReader>,
    piped: bool,
    mode: u8,
    job: &Job,
) -> PyResult<(Command, Option<PipeReader>)> {
    let (output, writer) = piped.then(io::pipe).transpose()?.unzip();
    let mut stdin = input.map(OwnedFd::from);
    let mut stdout = writer.map(OwnedFd::from);
    let mut stderr = None;
    let mut err_to_out = false;
    for (kind, t) in &p.redirs {
        // Python opens it, so Ctrl-C stops the wait for the other end of a named pipe.
        let open = |flags| -> PyResult<Option<OwnedFd>> {
            let fd = py.import("os")?.call_method1("open", (t, flags, 0o666));
            let fd = fd.map_err(|e| {
                let why = e.value(py).getattr("strerror");
                let Ok(why) = why.and_then(|s| s.extract::<String>()) else {
                    return e; // Ctrl-C
                };
                let (name, file) = (p.args[0].display(), t.display());
                shell_error(py, format!("{name}: {file}: {why}"), 1, &p.args)
            })?;
            Ok(Some(unsafe { OwnedFd::from_raw_fd(fd.extract()?) }))
        };
        let write = || open(libc::O_WRONLY | libc::O_CREAT | libc::O_TRUNC);
        let append = || open(libc::O_WRONLY | libc::O_CREAT | libc::O_APPEND);
        match kind {
            RedirKind::In => stdin = open(libc::O_RDONLY)?,
            RedirKind::HereStr => {
                // A file in memory: a pipe holds only the start of a long text, and the rest would
                // be lost if prsh ends before the command has read it.
                let fd = py.import("os")?.call_method1("memfd_create", ("<<<",))?;
                let mut file = unsafe { File::from_raw_fd(fd.extract()?) };
                file.write_all(&[t.as_bytes(), b"\n"].concat())?;
                file.rewind()?;
                stdin = Some(file.into());
            }
            RedirKind::Out => stdout = write()?,
            RedirKind::Append => stdout = append()?,
            RedirKind::Err => stderr = write()?,
            RedirKind::ErrAppend => stderr = append()?,
            RedirKind::ErrToOut => err_to_out = true,
        }
    }
    if err_to_out {
        stderr = Some(match &stdout {
            Some(fd) => fd.try_clone()?,
            None => io::stdout().as_fd().try_clone_to_owned()?,
        });
    }
    let completing = COMPLETING.load(Ordering::Relaxed);
    let stdio = |fd: Option<OwnedFd>, null| match fd {
        Some(fd) => Stdio::from(fd),
        None if null => Stdio::null(),
        None => Stdio::inherit(),
    };
    // Streams and background commands read nothing, everywhere. At the prompt, nor do those without
    // job control, which would take what is typed.
    let aside = mode == STREAM || mode == BACKGROUND || TERM.get().is_some() && job.term.is_none();
    let mut c = Command::new(&p.args[0]);
    c.args(&p.args[1..])
        .stdin(stdio(stdin, completing || aside))
        .stdout(stdio(stdout, false))
        .stderr(stdio(stderr, completing));
    // With job control, it can be stopped and resumed. Others keep ignoring, as the shell does, the
    // signals that stop a command: nothing could resume them.
    if job.term.is_some() {
        let (pgid, sessions, foreground) = (job.pgid, job.sessions, mode != BACKGROUND);
        // Runs in the child between fork and exec: only async-signal-safe calls.
        unsafe {
            c.pre_exec(move || {
                if sessions {
                    // At the prompt, a stream can't have the terminal: one that asks there fails,
                    // not waits.
                    libc::setsid();
                } else {
                    libc::setpgid(0, pgid);
                    if foreground {
                        libc::tcsetpgrp(STDIN, libc::getpgrp());
                    }
                }
                for s in [
                    libc::SIGINT,
                    libc::SIGQUIT,
                    libc::SIGTSTP,
                    libc::SIGTTIN,
                    libc::SIGTTOU,
                ] {
                    libc::signal(s, libc::SIG_DFL);
                }
                Ok(())
            });
        }
    }
    Ok((c, output))
}

/// `$?(...)`: whether the command succeeded. Its failure is `False`, not a `ShellError`. What
/// kept it from running (not found, a redirection's file) and Ctrl-C still raise.
fn status(py: Python, done: PyResult<()>) -> PyResult<Py<PyAny>> {
    let ok = match done {
        Ok(()) => true,
        Err(e) if e.is_instance_of::<ShellError>(py) => false,
        Err(e) => return Err(e),
    };
    Ok(PyBool::new(py, ok).to_owned().into_any().unbind())
}

enum Waited {
    Done,
    /// By Ctrl-Z.
    Stopped,
    /// By a signal, which Python must see: Ctrl-C during `wait()`.
    Interrupted,
}

/// How `wait_job` waits.
#[derive(Clone, Copy, PartialEq)]
enum Wait {
    /// For a statement (`$(cmd)`, `fg`): it has the terminal, and Ctrl-Z stops it.
    Run,
    /// For a command whose value is used (`x = $(cmd)`, `$?`): it has the terminal, and must
    /// end, so Ctrl-Z is undone.
    Value,
    /// For a background job (`job.wait()`): the terminal stays the shell's, and a signal ends
    /// the wait, so Python sees Ctrl-C.
    Background,
}

/// Waits for the job's processes that haven't ended. A foreground job gives the terminal back
/// to the shell afterwards, with what it changed there (`stty`) only if it succeeded: one that
/// failed or stopped may have left it in any state.
fn wait_job(shared: &Mutex<Job>, how: Wait) -> Waited {
    let term = lock(shared).term.filter(|_| how != Wait::Background);
    let stops = if term.is_some() { libc::WSTOPPED } else { 0 };
    let waited = loop {
        let (pid, pgid) = {
            let mut job = lock(shared);
            job.poll();
            let Some(c) = job.children.iter().find(|c| c.status.is_none()) else {
                break Waited::Done;
            };
            (c.pid, job.pgid)
        };
        // Only sees how it ended: `poll` collects it, with the lock, so that no thread finds it
        // gone before its status is stored.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let flags = libc::WEXITED | libc::WNOWAIT | stops;
        let r = unsafe { libc::waitid(libc::P_PID, pid as u32, &mut info, flags) };
        if r < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
            if how == Wait::Background {
                break Waited::Interrupted;
            }
        } else if r == 0 && info.si_code == libc::CLD_STOPPED {
            if how == Wait::Run {
                break Waited::Stopped;
            }
            unsafe {
                libc::tcsetpgrp(STDIN, pgid);
                libc::kill(-pgid, libc::SIGCONT);
            }
        }
    };
    if let Some(t) = term {
        let mut modes = lock(&t.modes);
        unsafe {
            libc::tcsetpgrp(STDIN, t.pgid);
            // Some programs leave the terminal non-blocking: a long output would then fail.
            let flags = libc::fcntl(STDIN, libc::F_GETFL);
            libc::fcntl(STDIN, libc::F_SETFL, flags & !libc::O_NONBLOCK);
            if matches!(waited, Waited::Done) && lock(shared).failure().is_none() {
                libc::tcgetattr(STDIN, &mut *modes);
            } else {
                libc::tcsetattr(STDIN, libc::TCSADRAIN, &*modes);
            }
        }
    }
    waited
}

/// Waits for a background job. Ctrl-C stops the wait, also when it ended the job too.
fn wait_background(py: Python, job: &Mutex<Job>) -> PyResult<()> {
    loop {
        let waited = py.detach(|| wait_job(job, Wait::Background));
        py.check_signals()?;
        if let Waited::Done = waited {
            return Ok(());
        }
    }
}

/// After waiting: a stopped job goes in the table, and the code that ran it stops, as on Ctrl-C. A
/// finished one raises if it failed.
fn finish(py: Python, job: Shared, waited: Waited, out: Option<&OsStr>) -> PyResult<()> {
    if let Waited::Stopped = waited {
        let text = lock(&job).text.clone();
        let id = add_job(job);
        print!("\n[{id}] stopped  {text}"); // the prompt ends the line, as it does after `^C`
        let _ = io::stdout().flush();
        return Err(PyKeyboardInterrupt::new_err(()));
    }
    let interrupted = |s| libc::WIFSIGNALED(s) && libc::WTERMSIG(s) == libc::SIGINT;
    if (lock(&job).children.iter()).any(|c| c.status.is_some_and(interrupted)) {
        return Err(PyKeyboardInterrupt::new_err(()));
    }
    check(py, &lock(&job), out)
}

/// Turns exit statuses into exceptions (pipefail: any failing command fails the pipeline).
fn check(py: Python, job: &Job, out: Option<&OsStr>) -> PyResult<()> {
    let Some((c, how, code)) = job.failure() else {
        return Ok(());
    };
    // The start of a long one: 100 arguments are more than 120 characters.
    let mut cmd = quote(&c.args[..c.args.len().min(100)]);
    if cmd.len() > 120 {
        cmd.truncate(cmd.floor_char_boundary(117));
        cmd.push_str("...");
    }
    let err = shell_error(py, format!("{cmd} {how}"), code, &c.args);
    if let Some(o) = out {
        let _ = err.value(py).setattr("out", o);
    }
    Err(err)
}

// -------------------------------------------------------------------- builtins and jobs

/// Takes a numbered job out of the table: the given one, else the last.
fn take_job(py: Python, args: &[OsString]) -> PyResult<Shared> {
    let mut jobs = lock(&JOBS);
    let idx = match args.get(1) {
        None => jobs.iter().rposition(|j| lock(j).id > 0),
        Some(a) => {
            let id: usize = a.to_string_lossy().parse().unwrap_or(0);
            jobs.iter().position(|j| id > 0 && lock(j).id == id)
        }
    };
    let idx = idx.ok_or_else(|| simple_error(py, "no such job".into()))?;
    Ok(jobs.remove(idx))
}

fn builtin(py: Python, name: &str, args: &[OsString]) -> PyResult<String> {
    if name == "cd" {
        return cd(py, args).map(|_| String::new());
    }
    if name == "exit" {
        return Err(match args {
            [_] => PySystemExit::new_err(0),
            [_, code] if let Ok(code) = code.to_string_lossy().parse::<i32>() => {
                PySystemExit::new_err(code)
            }
            _ => simple_error(py, "exit: takes one number, or nothing".into()),
        });
    }
    if TERM.get().is_none() {
        let msg = format!("{name}: no job control outside the interactive shell");
        return Err(simple_error(py, msg));
    }
    match name {
        "jobs" => {
            reap_jobs(true);
            Ok(lock(&JOBS)
                .iter()
                .map(|j| lock(j))
                .filter(|j| j.id > 0)
                .map(|j| {
                    let state = if j.stopped() { "stopped" } else { "running" };
                    format!("[{}] {state}  {}\n", j.id, j.text)
                })
                .collect())
        }
        "bg" => {
            let job = take_job(py, args)?;
            let msg = {
                let j = lock(&job);
                unsafe { libc::kill(-j.pgid, libc::SIGCONT) };
                format!("[{}] {}\n", j.id, j.text)
            };
            add_job(job);
            Ok(msg)
        }
        _ => {
            // fg
            let job = take_job(py, args)?;
            let pgid = {
                let j = lock(&job);
                println!("{}", j.text);
                j.pgid
            };
            unsafe {
                libc::tcsetpgrp(STDIN, pgid);
                libc::kill(-pgid, libc::SIGCONT);
            }
            let waited = py.detach(|| wait_job(&job, Wait::Run));
            finish(py, job, waited, None).map(|_| String::new())
        }
    }
}

fn cd(py: Python, args: &[OsString]) -> PyResult<()> {
    if args.len() > 2 {
        return Err(simple_error(py, "cd: too many arguments".into()));
    }
    let target = match args.get(1) {
        None => home(py)?,
        Some(a) if a == "-" => std::env::var_os("OLDPWD")
            .ok_or_else(|| simple_error(py, "cd: OLDPWD is not set".into()))?,
        Some(a) => a.clone(),
    };
    let old = std::env::current_dir();
    std::env::set_current_dir(&target)
        .map_err(|e| simple_error(py, format!("cd: {}: {}", target.display(), why(&e))))?;
    set_folder(py, "OLDPWD", old)?;
    set_folder(py, "PWD", std::env::current_dir())
}

/// Sets `PWD` (also as prsh starts: what started it may have left another folder's) or `OLDPWD`.
pub fn set_folder(py: Python, name: &str, dir: io::Result<PathBuf>) -> PyResult<()> {
    if let Ok(dir) = dir {
        // As text: a path would become a `pathlib.Path`, and import that.
        let dir = dir.into_os_string().into_pyobject(py)?;
        env_set(py, name, &dir)?;
    }
    Ok(())
}
