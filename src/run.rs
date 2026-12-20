//! Runtime of shell blocks: `__prsh_sh__`, `__prsh_env__`, builtins and job control.

use crate::syntax::{self, BACKGROUND, CAPTURE, Part, RedirKind, Word};
use pyo3::exceptions::{PyKeyboardInterrupt, PySyntaxError, PyTypeError};
use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyList, PyString, PyTuple};
use std::ffi::{OsStr, OsString};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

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

struct Term {
    fd: i32,
    pgid: i32,
    modes: libc::termios,
}

struct Job {
    id: usize,
    pgid: i32,
    pids: Vec<i32>,
    text: String,
}

static JOBS: Mutex<Vec<Job>> = Mutex::new(Vec::new());

/// Background commands started without job control (scripts, completion files): collected once
/// they end, so they don't stay as zombies. Only these pids: waiting for any child could take the
/// status another thread, or Python's `subprocess`, is waiting for.
static UNREAPED: Mutex<Vec<i32>> = Mutex::new(Vec::new());

fn reap_background() {
    let mut pids = UNREAPED.lock().unwrap_or_else(|e| e.into_inner());
    pids.retain(|&pid| unsafe { libc::waitpid(pid, std::ptr::null_mut(), libc::WNOHANG) } == 0);
}

const BUILTINS: [&str; 4] = ["cd", "jobs", "fg", "bg"];

/// Writes out what Python's `sys.stdout` and `sys.stderr` hold in their buffers.
pub fn flush_python(py: Python) {
    if let Ok(sys) = py.import("sys") {
        for stream in ["stdout", "stderr"] {
            if let Ok(s) = sys.getattr(stream) {
                let _ = s.call_method0("flush");
            }
        }
    }
}

/// The terminal, when commands get job control: in the interactive shell, but not while Tab runs a
/// completion file.
fn job_control() -> Option<&'static Term> {
    TERM.get().filter(|_| !COMPLETING.load(Ordering::Relaxed))
}

/// The job numbers, which Tab completes after `fg` and `bg`.
pub fn job_ids() -> Vec<String> {
    let jobs = JOBS.lock().unwrap_or_else(|e| e.into_inner());
    jobs.iter().map(|j| j.id.to_string()).collect()
}

pub fn builtin_names() -> &'static [&'static str] {
    &BUILTINS
}

fn shell_error(py: Python, msg: String, code: i32, cmd: &[OsString]) -> PyErr {
    let err = ShellError::new_err(msg);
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
        let fd = 0;
        if libc::isatty(fd) == 0 {
            return;
        }
        // Wait until we are in the foreground.
        loop {
            let pg = libc::getpgrp();
            if libc::tcgetpgrp(fd) == pg {
                break;
            }
            libc::kill(-pg, libc::SIGTTIN);
        }
        for s in [libc::SIGTSTP, libc::SIGTTIN, libc::SIGTTOU, libc::SIGQUIT] {
            libc::signal(s, libc::SIG_IGN);
        }
        let pid = libc::getpid();
        libc::setpgid(pid, pid); // fails harmlessly if we are a session leader
        let pgid = libc::getpgrp();
        libc::tcsetpgrp(fd, pgid);
        let mut modes: libc::termios = std::mem::zeroed();
        libc::tcgetattr(fd, &mut modes);
        let _ = TERM.set(Term { fd, pgid, modes });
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
    } else if value.is_instance_of::<PyString>() {
        environ.set_item(name, value)?;
    } else {
        environ.set_item(name, value.str()?)?;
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

fn is_list(v: &Bound<PyAny>) -> bool {
    v.is_instance_of::<PyList>() || v.is_instance_of::<PyTuple>()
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
            "a list must be a whole word: write @x, not text@x",
        ))
    } else {
        v.str()?.extract()
    }
}

/// Expands one word into zero or more arguments.
fn expand(
    py: Python,
    word: &Word,
    slots: &Bound<PyTuple>,
    out: &mut Vec<OsString>,
) -> PyResult<()> {
    if let [Part::Slot(i)] = word.as_slice() {
        let v = slots.get_item(*i)?;
        if is_list(&v) {
            for item in v.try_iter()? {
                out.push(to_os(&item?)?);
            }
            return Ok(());
        }
    }
    let mut s = OsString::new();
    let mut pattern = String::new();
    let mut glob = false;
    let add = |s: &mut OsString, pattern: &mut String, part: &OsStr| {
        s.push(part);
        pattern.push_str(&glob::Pattern::escape(&part.to_string_lossy()));
    };
    for (k, part) in word.iter().enumerate() {
        match part {
            Part::Lit(t, quoted) => {
                let mut t = t.as_str();
                if k == 0 && !quoted && ((t == "~" && word.len() == 1) || t.starts_with("~/")) {
                    add(&mut s, &mut pattern, &home(py)?);
                    t = &t[1..];
                }
                if !quoted && t.contains(['*', '?', '[']) {
                    glob = true;
                    s.push(t);
                    pattern.push_str(t);
                } else {
                    add(&mut s, &mut pattern, OsStr::new(t));
                }
            }
            Part::Slot(i) => add(&mut s, &mut pattern, &to_os(&slots.get_item(*i)?)?),
            Part::Env(name) => {
                let v = env_get(name)
                    .ok_or_else(|| simple_error(py, format!("${{{name}}} is not set")))?;
                add(&mut s, &mut pattern, &v);
            }
        }
    }
    if !glob {
        out.push(s);
        return Ok(());
    }
    let opts = glob::MatchOptions {
        case_sensitive: true,
        require_literal_separator: true,
        require_literal_leading_dot: true,
    };
    let paths = glob::glob_with(&pattern, opts)
        .map_err(|e| simple_error(py, format!("bad pattern {pattern}: {e}")))?;
    let before = out.len();
    out.extend(paths.flatten().map(|p| p.into_os_string()));
    if out.len() == before {
        return Err(simple_error(py, format!("no match for {pattern}")));
    }
    Ok(())
}

// -------------------------------------------------------------------- execution

struct Proc {
    args: Vec<OsString>,
    redirs: Vec<(RedirKind, OsString)>,
}

fn display(args: &[OsString]) -> String {
    let mut s = String::new();
    for a in args {
        if !s.is_empty() {
            s.push(' ');
        }
        s.push_str(&a.to_string_lossy());
        if s.len() > 120 {
            s.truncate(s.floor_char_boundary(117));
            s.push_str("...");
            break;
        }
    }
    s
}

/// A pipeline as `-x` shows it: expanded, and quoted so it reads (and pastes) as one `$(...)`.
fn trace(procs: &[Proc], mode: u8) -> String {
    let cmds: Vec<String> = procs
        .iter()
        .map(|p| {
            let mut words: Vec<String> = p.args.iter().map(|a| quote(a)).collect();
            for (kind, target) in &p.redirs {
                let op = match kind {
                    RedirKind::In => "<",
                    RedirKind::HereStr => "<<<",
                    RedirKind::Out => ">",
                    RedirKind::Append => ">>",
                    RedirKind::Err => "2>",
                    RedirKind::ErrAppend => "2>>",
                    RedirKind::ErrToOut => {
                        words.push("2>&1".into());
                        continue;
                    }
                };
                words.push(format!("{op} {}", quote(target)));
            }
            words.join(" ")
        })
        .collect();
    let background = if mode == BACKGROUND { " &" } else { "" };
    format!("{}{background}", cmds.join(" | "))
}

/// An argument as it would be written: as it is, or in `'...'` if it has anything but letters,
/// digits and `-_./=:,+%`.
fn quote(arg: &OsStr) -> String {
    let s = arg.to_string_lossy();
    if !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./=:,+%".contains(c))
    {
        return s.into_owned();
    }
    format!("'{}'", s.replace('\'', r"'\''"))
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
            expand(py, w, slots, &mut args)?;
        }
        if args.is_empty() {
            return Err(simple_error(py, "empty command".into()));
        }
        let mut redirs = Vec::new();
        for (kind, target) in &cmd.redirs {
            let mut t = Vec::new();
            if let Some(w) = target {
                expand(py, w, slots, &mut t)?;
            }
            if *kind != RedirKind::ErrToOut && t.len() != 1 {
                return Err(simple_error(
                    py,
                    "a redirection needs exactly one file name".into(),
                ));
            }
            redirs.push((*kind, t.pop().unwrap_or_default()));
        }
        procs.push(Proc { args, redirs });
    }

    flush_python(py); // keep Python's own output in order with the commands' output
    if TRACE.load(Ordering::Relaxed) && !COMPLETING.load(Ordering::Relaxed) {
        eprintln!("+ {}", trace(&procs, mode));
    }

    if let Some(name) = procs[0].args[0].to_str().filter(|n| BUILTINS.contains(n)) {
        if procs.len() > 1 {
            return Err(simple_error(
                py,
                format!("{name} can't be used in a pipeline"),
            ));
        }
        let out = builtin(py, name, &procs[0].args)?;
        return if mode == CAPTURE {
            Ok(PyString::new(py, out.trim_end_matches('\n'))
                .into_any()
                .unbind())
        } else {
            print!("{out}");
            let _ = io::stdout().flush();
            Ok(py.None())
        };
    }
    execute(py, procs, mode, text)
}

/// Opens the files of the redirections and wires the pipes, then spawns every process.
fn execute(py: Python, procs: Vec<Proc>, mode: u8, text: &str) -> PyResult<Py<PyAny>> {
    reap_background();
    let completing = COMPLETING.load(Ordering::Relaxed);
    let term = job_control();
    let foreground = mode != BACKGROUND;
    let n = procs.len();
    let mut pids = Vec::new();
    let mut pgid = 0;
    let mut next_stdin: Option<OwnedFd> = None;
    let mut capture = None;
    let mut here_strings = Vec::new();
    let mut failure: Option<PyErr> = None;

    for (k, p) in procs.iter().enumerate() {
        let mut setup = || -> io::Result<Command> {
            let mut stdin = next_stdin.take();
            let mut stdout: Option<OwnedFd> = None;
            if k + 1 < n {
                let (r, w) = io::pipe()?;
                next_stdin = Some(r.into());
                stdout = Some(w.into());
            } else if mode == CAPTURE {
                let (r, w) = io::pipe()?;
                capture = Some(r);
                stdout = Some(w.into());
            }
            let mut stderr: Option<OwnedFd> = None;
            let mut err_to_out = false;
            for (kind, t) in &p.redirs {
                // The file, or an error that names it.
                let named = |f: io::Result<File>| {
                    f.map(OwnedFd::from).map_err(|e| {
                        io::Error::new(e.kind(), format!("{}: {e}", t.to_string_lossy()))
                    })
                };
                let open = |append: bool| {
                    named(
                        OpenOptions::new()
                            .write(true)
                            .create(true)
                            .append(append)
                            .truncate(!append)
                            .open(t),
                    )
                };
                match kind {
                    RedirKind::In => stdin = Some(named(File::open(t))?),
                    RedirKind::HereStr => {
                        let (r, w) = io::pipe()?;
                        stdin = Some(r.into());
                        let mut data = t.as_bytes().to_vec();
                        data.push(b'\n');
                        here_strings.push((w, data));
                    }
                    RedirKind::Out => stdout = Some(open(false)?),
                    RedirKind::Append => stdout = Some(open(true)?),
                    RedirKind::Err => stderr = Some(open(false)?),
                    RedirKind::ErrAppend => stderr = Some(open(true)?),
                    RedirKind::ErrToOut => err_to_out = true,
                }
            }
            if err_to_out {
                stderr = Some(match &stdout {
                    Some(fd) => fd.try_clone()?,
                    None => io::stdout().as_fd().try_clone_to_owned()?,
                });
            }
            let mut c = Command::new(&p.args[0]);
            c.args(&p.args[1..]);
            match stdin {
                Some(fd) => c.stdin(Stdio::from(fd)),
                None if completing => c.stdin(Stdio::null()),
                None => &mut c,
            };
            if let Some(fd) = stdout {
                c.stdout(Stdio::from(fd));
            }
            match stderr {
                Some(fd) => c.stderr(Stdio::from(fd)),
                None if completing => c.stderr(Stdio::null()),
                None => &mut c,
            };
            // The interactive shell ignores signals its children must not.
            if let Some(t) = TERM.get() {
                let (fd, pg, jobs) = (t.fd, pgid, term.is_some());
                // Runs in the child between fork and exec: only async-signal-safe calls.
                unsafe {
                    c.pre_exec(move || {
                        if jobs {
                            libc::setpgid(0, pg);
                            if foreground {
                                libc::tcsetpgrp(fd, libc::getpgrp());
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
            Ok(c)
        };
        // The Command (and the parent's copies of the pipe ends) is dropped right after spawning.
        let name = p.args[0].to_string_lossy();
        let spawned = match setup() {
            Ok(mut c) => c.spawn().map_err(|e| match e.kind() {
                io::ErrorKind::NotFound => {
                    shell_error(py, format!("command not found: {name}"), 127, &p.args)
                }
                io::ErrorKind::PermissionDenied => {
                    shell_error(py, format!("permission denied: {name}"), 126, &p.args)
                }
                _ => shell_error(py, format!("{name}: {e}"), 1, &p.args),
            }),
            Err(e) => Err(shell_error(py, format!("{name}: {e}"), 1, &p.args)),
        };
        match spawned {
            Ok(child) => {
                let pid = child.id() as i32;
                if let Some(t) = term {
                    if pgid == 0 {
                        pgid = pid;
                    }
                    unsafe {
                        libc::setpgid(pid, pgid);
                        if foreground {
                            libc::tcsetpgrp(t.fd, pgid);
                        }
                    }
                }
                pids.push(pid);
            }
            Err(e) => {
                failure = Some(e);
                break;
            }
        }
    }
    drop(next_stdin);
    for (mut w, data) in here_strings {
        std::thread::spawn(move || {
            let _ = w.write_all(&data);
        });
    }

    if mode == BACKGROUND && failure.is_none() {
        // A job number only means something where `fg` works: in the interactive shell.
        if term.is_some() {
            let id = add_job(pgid.max(pids[0]), pids.clone(), text.to_string());
            println!("[{id}] {}", pids[pids.len() - 1]);
        } else {
            UNREAPED
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .extend(&pids);
        }
        return Ok(py.None());
    }

    let job_pgid = pgid;
    let (out, waited) = py.detach(move || {
        let reader = capture.map(|mut r| {
            std::thread::spawn(move || {
                let mut v = Vec::new();
                let _ = r.read_to_end(&mut v);
                v
            })
        });
        let waited = wait_job(&pids, job_pgid, mode != CAPTURE);
        (reader.map(|t| t.join().unwrap_or_default()), waited)
    });

    if let Some(e) = failure {
        return Err(e);
    }
    match waited {
        Waited::Stopped(rest) => {
            let id = add_job(job_pgid, rest, text.to_string());
            println!("\n[{id}] stopped  {text}");
            Ok(py.None())
        }
        Waited::Done(statuses) => {
            let out = out.map(|mut v| {
                while v.last() == Some(&b'\n') {
                    v.pop();
                }
                OsString::from_vec(v)
            });
            let args: Vec<&[OsString]> = procs.iter().map(|p| p.args.as_slice()).collect();
            check(py, &statuses, &args, out.as_deref())?;
            Ok(match out {
                Some(o) => o.into_pyobject(py)?.into_any().unbind(),
                None => py.None(),
            })
        }
    }
}

enum Waited {
    Done(Vec<i32>),
    /// Ctrl-Z: the pids still to wait for.
    Stopped(Vec<i32>),
}

/// Waits for every process of a job. Gives the terminal back to the shell afterwards.
fn wait_job(pids: &[i32], pgid: i32, allow_stop: bool) -> Waited {
    let term = job_control();
    let flags = if term.is_some() { libc::WUNTRACED } else { 0 };
    let mut statuses = vec![0; pids.len()];
    let mut stopped = None;
    'outer: for (k, &pid) in pids.iter().enumerate() {
        loop {
            let mut st = 0;
            let r = unsafe { libc::waitpid(pid, &mut st, flags) };
            if r < 0 {
                if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                break;
            }
            if libc::WIFSTOPPED(st) {
                if allow_stop {
                    stopped = Some(pids[k..].to_vec());
                    break 'outer;
                }
                // Ctrl-Z is ignored for captured commands: resume them.
                if let Some(t) = term {
                    unsafe {
                        libc::tcsetpgrp(t.fd, pgid);
                        libc::kill(-pgid, libc::SIGCONT);
                    }
                }
                continue;
            }
            statuses[k] = st;
            break;
        }
    }
    if let Some(t) = term {
        unsafe {
            libc::tcsetpgrp(t.fd, t.pgid);
            libc::tcsetattr(t.fd, libc::TCSADRAIN, &t.modes);
        }
    }
    match stopped {
        Some(rest) => Waited::Stopped(rest),
        None => Waited::Done(statuses),
    }
}

/// Turns exit statuses into exceptions (pipefail: any failing command fails the pipeline).
fn check(py: Python, statuses: &[i32], args: &[&[OsString]], out: Option<&OsStr>) -> PyResult<()> {
    if statuses
        .iter()
        .any(|&s| libc::WIFSIGNALED(s) && libc::WTERMSIG(s) == libc::SIGINT)
    {
        return Err(PyKeyboardInterrupt::new_err(()));
    }
    for (k, &s) in statuses.iter().enumerate() {
        let (msg, code) = if libc::WIFSIGNALED(s) {
            let sig = libc::WTERMSIG(s);
            if sig == libc::SIGPIPE {
                continue; // its reader stopped reading: normal, e.g. `yes | head`
            }
            let name = unsafe { std::ffi::CStr::from_ptr(libc::strsignal(sig)) };
            (
                format!("was killed by signal {sig} ({})", name.to_string_lossy()),
                128 + sig,
            )
        } else if libc::WIFEXITED(s) && libc::WEXITSTATUS(s) != 0 {
            let code = libc::WEXITSTATUS(s);
            (format!("exited with status {code}"), code)
        } else {
            continue;
        };
        let err = shell_error(py, format!("'{}' {msg}", display(args[k])), code, args[k]);
        if let Some(o) = out {
            let _ = err.value(py).setattr("out", o);
        }
        return Err(err);
    }
    Ok(())
}

// -------------------------------------------------------------------- builtins and jobs

fn add_job(pgid: i32, pids: Vec<i32>, text: String) -> usize {
    let mut jobs = JOBS.lock().unwrap_or_else(|e| e.into_inner());
    let id = jobs.iter().map(|j| j.id).max().unwrap_or(0) + 1;
    jobs.push(Job {
        id,
        pgid,
        pids,
        text,
    });
    id
}

fn take_job(py: Python, args: &[OsString]) -> PyResult<Job> {
    let mut jobs = JOBS.lock().unwrap_or_else(|e| e.into_inner());
    let idx = match args.get(1) {
        None => jobs.len().checked_sub(1),
        Some(a) => {
            let id: usize = a.to_string_lossy().parse().unwrap_or(0);
            jobs.iter().position(|j| j.id == id)
        }
    };
    let idx = idx.ok_or_else(|| simple_error(py, "no such job".into()))?;
    Ok(jobs.remove(idx))
}

fn builtin(py: Python, name: &str, args: &[OsString]) -> PyResult<String> {
    if name == "cd" {
        return cd(py, args).map(|_| String::new());
    }
    let Some(t) = TERM.get() else {
        return Err(simple_error(
            py,
            format!("{name}: no job control outside the interactive shell"),
        ));
    };
    match name {
        "jobs" => {
            reap_jobs();
            let jobs = JOBS.lock().unwrap_or_else(|e| e.into_inner());
            Ok(jobs
                .iter()
                .map(|j| format!("[{}] {}\n", j.id, j.text))
                .collect())
        }
        "bg" => {
            let job = take_job(py, args)?;
            unsafe { libc::kill(-job.pgid, libc::SIGCONT) };
            let msg = format!("[{}] {} &\n", job.id, job.text);
            JOBS.lock().unwrap_or_else(|e| e.into_inner()).push(job);
            Ok(msg)
        }
        _ => {
            // fg
            let job = take_job(py, args)?;
            println!("{}", job.text);
            unsafe {
                libc::tcsetpgrp(t.fd, job.pgid);
                libc::kill(-job.pgid, libc::SIGCONT);
            }
            let (pids, pgid) = (job.pids.clone(), job.pgid);
            match py.detach(move || wait_job(&pids, pgid, true)) {
                Waited::Stopped(rest) => {
                    let id = add_job(job.pgid, rest, job.text.clone());
                    println!("\n[{id}] stopped  {}", job.text);
                    Ok(String::new())
                }
                Waited::Done(statuses) => {
                    let args = vec![OsString::from(&job.text)];
                    let refs: Vec<&[OsString]> = statuses.iter().map(|_| args.as_slice()).collect();
                    check(py, &statuses, &refs, None).map(|_| String::new())
                }
            }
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
    let old = std::env::current_dir().ok();
    std::env::set_current_dir(&target)
        .map_err(|e| simple_error(py, format!("cd: {}: {e}", target.to_string_lossy())))?;
    if let Some(old) = old {
        env_set(py, "OLDPWD", &old.into_pyobject(py)?.into_any())?;
    }
    if let Ok(new) = std::env::current_dir() {
        env_set(py, "PWD", &new.into_pyobject(py)?.into_any())?;
    }
    Ok(())
}

/// Collects finished background jobs and reports them. Called before each prompt.
pub fn reap_jobs() {
    reap_background(); // those of a script before `-i`
    let mut jobs = JOBS.lock().unwrap_or_else(|e| e.into_inner());
    jobs.retain_mut(|job| {
        job.pids.retain(|&pid| {
            let mut st = 0;
            let r = unsafe { libc::waitpid(pid, &mut st, libc::WNOHANG) };
            r == 0 // still running (or stopped)
        });
        if job.pids.is_empty() {
            println!("[{}] done  {}", job.id, job.text);
        }
        !job.pids.is_empty()
    });
}
