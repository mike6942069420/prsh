/// As std's, but without a panic when the reader is gone (`prsh -x s.prsh 2>&1 | head`).
macro_rules! eprintln {
    ($($text:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), $($text)*);
    }};
}

mod complete;
mod repl;
mod run;
mod syntax;

use pyo3::exceptions::{PyBrokenPipeError, PyKeyboardInterrupt, PySyntaxError, PySystemExit};
use pyo3::ffi;
use pyo3::prelude::*;
use std::ffi::{CString, OsStr, OsString};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

const USAGE: &str = "usage: prsh [-x] [-i] [--norc] [FILE | -c CODE | -] [ARG...]
       prsh --check FILE...
       prsh --translate FILE...

With no FILE, -c or -, prsh starts the interactive shell, or runs the script on
stdin if there is no terminal. ${0} is FILE (or -c, -) and ${1}... are the ARGs.

  FILE                 run the script in FILE
  -c CODE              run CODE
  -                    run the script read from stdin
  -x                   print each command to stderr before running it
  -i                   after the script, start the interactive shell
  --norc               leave out ~/.prshrc, the history and completion files
  --check FILE...      check the scripts for syntax errors without running them
  --translate FILE...  print the Python code the scripts are translated to
  -h, --help           show this help
  -V, --version        show the version";

/// `--norc`: prsh itself uses none of the user's files.
static NORC: AtomicBool = AtomicBool::new(false);

fn main() {
    let mut args: Vec<OsString> = std::env::args_os().collect();
    // Options come first, apart or together: `-x -i`, `-xi`, `-xc CODE`.
    let mut interactive = false;
    while let Some(option) = args.get(1).and_then(|a| a.to_str()) {
        match option.as_bytes() {
            b"--norc" => NORC.store(true, Ordering::Relaxed),
            [b'-', b'x', ..] => run::TRACE.store(true, Ordering::Relaxed),
            [b'-', b'i', ..] => interactive = true,
            _ => break,
        }
        let more = !option.starts_with("--") && option.len() > 2;
        let others = more.then(|| format!("-{}", &option[2..]).into());
        args.splice(1..2, others);
    }
    let first = args.get(1).map(|a| a.to_string_lossy());
    let others = match (first.as_deref(), args.get(3)) {
        (Some("--end"), Some(others)) => others.as_encoded_bytes().to_vec(),
        _ => std::fs::read("/proc/thread-self/children").unwrap_or_default(),
    };
    let _ = run::OTHERS.set(CString::new(others).unwrap_or_default());
    // `${0}` and the script's arguments, after the options.
    let argv = |name: &str, from: usize| {
        let rest = args.iter().skip(from).cloned();
        std::iter::once(OsString::from(name)).chain(rest).collect()
    };
    // Unlike `println!`, no panic when the reader is gone (`prsh --help | true`).
    let show = |text| drop(writeln!(std::io::stdout(), "{text}"));
    match first.as_deref() {
        Some("-h" | "--help") => return show(USAGE),
        Some("-V" | "--version") => return show(concat!("prsh ", env!("CARGO_PKG_VERSION"))),
        Some("--end") => run::end_of(args.get(2)), // what a signal turns prsh into
        _ => {}
    }
    // Interactive only when it can also draw on the terminal, which it does on stderr: `x = $prsh`
    // and `prsh 2> file` read a script.
    let terminal = (0..3).all(|fd| unsafe { libc::isatty(fd) } == 1);
    if interactive && !terminal {
        std::process::exit(usage_error("-i needs a terminal"));
    }
    init_python();
    let code = match first.as_deref() {
        None if terminal => repl::run(true),
        None | Some("-") => run_script(None, "<stdin>", argv("-", 2), "", interactive),
        Some("-c") => match args.get(2).and_then(|c| c.to_str()) {
            None => usage_error("-c needs CODE"),
            src => run_script(src, "<string>", argv("-c", 3), "", interactive),
        },
        Some(flag @ ("--check" | "--translate")) if args.len() > 2 => {
            check(flag == "--translate", &args[2..])
        }
        Some(flag @ ("--check" | "--translate")) => usage_error(&format!("{flag} needs FILEs")),
        Some(a) if a.starts_with('-') => usage_error(&format!("unknown option {a}")),
        _ => match read(args[1].as_ref()) {
            Some(src) => {
                // Absolute, like Python: tracebacks still find the file after a `cd`.
                let path = std::path::absolute(&args[1]).unwrap_or_default();
                // The modules it imports are next to the file itself, also through a link.
                let file = path.canonicalize().unwrap_or_else(|_| path.clone());
                let dir = file.parent().unwrap_or(&file);
                run_script(Some(&src), &path, args[1..].to_vec(), dir, interactive)
            }
            None => 2,
        },
    };
    exit(Ok(code));
}

fn usage_error(msg: &str) -> i32 {
    eprintln!("prsh: {msg}\n{USAGE}");
    2
}

/// The script on stdin. Python reads it, so Ctrl-C stops the reading: Rust's `read_to_string`
/// would retry after the signal.
fn read_stdin(py: Python) -> PyResult<String> {
    py.import("sys")?
        .getattr("stdin")?
        .call_method0("read")?
        .extract()
}

/// The text of a script, unless it can't be read, which it then says.
fn read(path: &Path) -> Option<String> {
    std::fs::read_to_string(path)
        .inspect_err(|e| eprintln!("prsh: {}: {}", path.display(), why(e)))
        .ok()
}

/// An error's text, without the "(os error 2)" that Rust adds to the system's.
pub fn why(e: &impl std::fmt::Display) -> String {
    let text = e.to_string();
    text.split(" (os error").next().unwrap_or(&text).into()
}

/// Starts Python and adds prsh's names to its builtins, so they work in every module without an
/// import. `import name` also finds `name.prsh`, after `name.py`.
///
/// Python doesn't set its signal handlers itself: `set_argv` does it, so Ctrl-C ends prsh quietly
/// until then, and programs don't inherit SIGXFSZ ignored. SIGCHLD gets its default back: whatever
/// started prsh may have left it ignored, the kernel would then drop exit statuses, and a failing
/// command would look like a success. So do those that Rust handles, as in any Python program.
fn init_python() {
    unsafe {
        for s in [libc::SIGCHLD, libc::SIGSEGV, libc::SIGBUS] {
            libc::signal(s, libc::SIG_DFL);
        }
        let mut config = std::mem::MaybeUninit::uninit();
        ffi::PyConfig_InitPythonConfig(config.as_mut_ptr());
        let mut config = config.assume_init();
        let _ = config.perf_profiling; // prsh needs Python 3.12 or newer, which has it
        config.install_signal_handlers = 0;
        // As `python3 -I`: Python loads nothing from `~/.local` and `PYTHONPATH` either.
        config.isolated = i32::from(NORC.load(Ordering::Relaxed));
        let status = ffi::Py_InitializeFromConfig(&config);
        ffi::PyConfig_Clear(&mut config);
        if ffi::PyStatus_Exception(status) != 0 {
            ffi::Py_ExitStatusException(status);
        }
        ffi::PyEval_SaveThread();
    }
    Python::attach(|py| -> PyResult<()> {
        // pyo3 makes this type at its first error, and hangs if no memory is left by then.
        py.get_type::<pyo3::panic::PanicException>();
        let b = py.import("builtins")?;
        b.setattr("ShellError", py.get_type::<run::ShellError>())?;
        b.setattr("__prsh_sh__", wrap_pyfunction!(run::sh, py)?)?;
        b.setattr("__prsh_env__", Py::new(py, run::Env)?)?;
        b.setattr("__prsh_compile__", wrap_pyfunction!(compile_module, py)?)?;
        // Under the name of importlib's own file, for tracebacks to leave it out too.
        let file = c"<frozen importlib._bootstrap_external>";
        PyModule::from_code(py, IMPORT_PRSH, file, c"_prsh").map(drop)
    })
    .expect("prsh: cannot set up Python");
}

/// Teaches `import` the `.prsh` files. Their translation isn't cached in `__pycache__`: a newer
/// prsh could translate them differently.
const IMPORT_PRSH: &std::ffi::CStr = cr#"
import _frozen_importlib_external as m, sys  # importlib's own, already loaded

# Not importlib's own `SourceFileLoader`: it caches, and pytest reads the files of one as Python.
class PrshLoader(m.FileLoader, m.SourceLoader):
    def __new__(cls, name, path):  # none for `copy.prsh`: modules of Python import its `copy`
        return None if name in sys.stdlib_module_names else super().__new__(cls)

    def source_to_code(self, data, path, *_, **__):
        own = m._bootstrap._call_with_frames_removed  # tracebacks leave out what leads there
        return own(__prsh_compile__, data.decode(), path)  # UTF-8, like scripts

loaders = m._get_supported_file_loaders() + [(PrshLoader, [".prsh"])]
sys.path_hooks.insert(0, m.FileFinder.path_hook(*loaders))
sys.path_importer_cache.clear()
"#;

/// `__prsh_compile__`: the code of a `.prsh` module, for `IMPORT_PRSH`.
#[pyfunction]
fn compile_module<'py>(py: Python<'py>, src: &str, path: OsString) -> PyResult<Bound<'py, PyAny>> {
    Ok(compile(py, src, &path, false)?.1)
}

/// Sets `${0}`, `${1}`..., `sys.argv` and `${PWD}`, and where imports are looked up: first in a
/// script's folder, but last in the current one (`""`, without a script file), so that its files
/// replace no module that Python or prsh imports. From then on, Ctrl-C raises `KeyboardInterrupt`.
pub fn set_argv(py: Python, argv: Vec<OsString>, path0: &OsStr) -> PyResult<()> {
    let sys = py.import("sys")?;
    sys.setattr("orig_argv", std::env::args_os().collect::<Vec<_>>())?;
    sys.setattr("argv", argv.clone())?;
    let path = sys.getattr("path")?;
    let at = if path0.is_empty() { path.len()? } else { 0 };
    path.call_method1("insert", (at, path0))?;
    let _ = run::ARGV.set(argv);
    run::set_folder(py, "PWD", std::env::current_dir())?;
    py.import("_signal")?; // sets Python's signal handlers
    run::end_on_signals();
    Ok(())
}

/// `--check`: translates and compiles each file, without running it, and reports the errors.
/// With `print` (`--translate`), also prints the Python, for linters.
fn check(print: bool, files: &[OsString]) -> i32 {
    Python::attach(|py| {
        let mut code = 0;
        for path in files {
            let Some(src) = read(path.as_ref()) else {
                code = 2;
                continue;
            };
            match compile(py, &src, path, false) {
                Ok((python, _)) if print => {
                    if std::io::stdout().write_all(python.as_bytes()).is_err() {
                        break; // its reader stopped reading: `prsh --translate s.prsh | head`
                    }
                }
                Ok(_) => {}
                Err(e) => {
                    report(py, e);
                    code = code.max(1);
                }
            }
        }
        code
    })
}

/// Translates and runs prsh code in `__main__`. `single` is the REPL mode, where expression
/// values are printed.
pub fn exec(py: Python, src: &str, filename: &OsStr, single: bool) -> PyResult<()> {
    let (_, compiled) = compile(py, src, filename, single)?;
    if single || filename == "<string>" {
        // The prompt, `-c`: tracebacks get their lines, as in Python. They read a file's themselves.
        let lines = (&compiled, src, filename);
        let _ = py
            .import("linecache")?
            .call_method1("_register_code", lines);
    }
    let globals = py.import("__main__")?.dict();
    let ran = py
        .import("builtins")?
        .call_method1("exec", (compiled, globals));
    // A Ctrl-C that Python hasn't raised yet, such as one that stopped the wait of a stream that
    // was left early, at the end of the code, stops this code, not the next.
    let ran = ran.and_then(|_| py.check_signals());
    let _ = run::flush_python(py); // before its error, as Python does: `prsh s.prsh > log 2>&1`
    ran
}

/// Translates prsh code to Python and compiles it, without running it.
pub fn compile<'py>(
    py: Python<'py>,
    src: &str,
    filename: &OsStr,
    single: bool,
) -> PyResult<(String, Bound<'py, PyAny>)> {
    // As Python reads a file: without a byte order mark, and with `\n` for `\r\n`.
    let src = &src.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let code = syntax::translate(src).map_err(|e| {
        let (line, col) = syntax::line_col(src, e.pos);
        let text = src.lines().nth(line - 1).unwrap_or("").to_string();
        PySyntaxError::new_err((e.msg, (filename.to_os_string(), line, col, text)))
    })?;
    let text = CString::new(&*code)
        .map_err(|_| PySyntaxError::new_err("source code cannot contain null bytes"))?;
    // Without column positions: a translated line is longer than the line the user wrote, so
    // tracebacks would mark the wrong part of it with `^^^`.
    unsafe extern "C" {
        fn _Py_GetConfig() -> *mut ffi::PyConfig;
    }
    let columns = unsafe { &raw mut (*_Py_GetConfig()).code_debug_ranges };
    let before = unsafe { columns.replace(0) };
    let compiled = if single {
        // The prompt shows each expression line's value, also in a paste of several lines:
        // "single" mode takes one statement, so they go in one `Interactive` block, as Python's
        // own prompt does. 0x400 is `PyCF_ONLY_AST`, `_ast` the built-in module behind `ast`.
        let compile = py.import("builtins")?.getattr("compile")?;
        let tree = compile.call1((&code, filename, "exec", 0x400));
        tree.and_then(|tree| {
            let block = py.import("_ast")?.getattr("Interactive")?;
            let block = block.call1((tree.getattr("body")?,))?;
            // Each input has its own name, for tracebacks to find its lines. They show `<stdin>`.
            static INPUTS: AtomicUsize = AtomicUsize::new(0);
            let name = format!("<stdin-{}>", INPUTS.fetch_add(1, Ordering::Relaxed));
            compile.call1((block, name, "single"))
        })
    } else {
        // Not Python's `compile()`: it makes the classes of syntax trees first, which costs each
        // script 1 ms (with freeing them at its end). 0x800 is `PyCF_IGNORE_COOKIE`: scripts are
        // UTF-8, and Python would take `# Video encoding: h264` for the name of another one.
        let name = filename.into_pyobject(py)?;
        let mut flags = ffi::PyCompilerFlags {
            cf_flags: 0x800,
            cf_feature_version: 0,
        };
        let (text, name, start) = (text.as_ptr(), name.as_ptr(), ffi::Py_file_input);
        unsafe {
            let code = ffi::Py_CompileStringObject(text, name, start, &mut flags, -1);
            Bound::from_owned_ptr_or_err(py, code)
        }
    };
    unsafe { *columns = before };
    let compiled = compiled.inspect_err(|e| show_original_line(py, e, src, &code))?;
    Ok((code, compiled))
}

/// A syntax error found by Python points into the translated code. On a line the translation
/// changed, show the user's line, without a column: counted in the translated line, it would mark
/// the wrong place.
fn show_original_line(py: Python, e: &PyErr, src: &str, code: &str) {
    let v = e.value(py);
    let Ok(line) = v.getattr("lineno").and_then(|l| l.extract::<usize>()) else {
        return; // not a syntax error
    };
    let original = src.lines().nth(line.saturating_sub(1)).unwrap_or("");
    if code.lines().nth(line.saturating_sub(1)).unwrap_or("") != original {
        let _ = v.setattr("text", original);
        let _ = v.setattr("offset", py.None());
        // Python 3.14+ keeps the source here and prints the line (and typo hints) from it.
        let _ = v.setattr("_metadata", py.None());
        let msg = v.getattr("msg").and_then(|msg| msg.extract::<String>());
        if msg.is_ok_and(|msg| msg == "expected ':'") && format!("{original} ").contains(": ") {
            let msg = "expected ':' (put the command in brackets when more follows it)";
            let _ = v.setattr("msg", msg); // `if $? test -f x:`
        }
    }
}

pub enum Outcome {
    /// `exit()` / `sys.exit()` was called.
    Exit(i32),
    /// An exception was printed. The value is the exit code a script would use.
    Error(i32),
    /// Ctrl-C (an uncaught `KeyboardInterrupt`): nothing is printed, as in bash.
    Interrupted,
}

/// Prints an exception like Python does and tells what it means for the exit code.
pub fn report(py: Python, err: PyErr) -> Outcome {
    if err.is_instance_of::<PyKeyboardInterrupt>(py) {
        return Outcome::Interrupted;
    }
    let v = err.value(py);
    if err.is_instance_of::<PySystemExit>(py) {
        let code = v.getattr("code").ok().filter(|c| !c.is_none());
        return Outcome::Exit(code.map_or(0, |c| {
            c.extract().unwrap_or_else(|_| {
                // To `sys.stderr`, as Python does.
                unsafe { ffi::PySys_FormatStderr(c"%S\n".as_ptr(), c.as_ptr()) };
                1
            })
        }));
    }
    let code = if err.is_instance_of::<run::ShellError>(py) {
        v.getattr("code").and_then(|c| c.extract()).unwrap_or(1)
    } else {
        1
    };
    err.print_and_set_sys_last_vars(py); // `sys.excepthook` shows it, `pdb.pm()` finds it
    Outcome::Error(code)
}

/// Without `src`, the script is on stdin. With `interactive` (`-i`), the interactive shell follows,
/// whatever happened, in the script's namespace, without `~/.prshrc`.
fn run_script(
    src: Option<&str>,
    filename: impl AsRef<OsStr>,
    argv: Vec<OsString>,
    path0: impl AsRef<OsStr>,
    interactive: bool,
) -> i32 {
    let (filename, path0) = (filename.as_ref(), path0.as_ref());
    let code = Python::attach(|py| {
        let result = set_argv(py, argv, path0).and_then(|_| {
            if filename != "<string>" {
                py.import("__main__")?.setattr("__file__", filename)?;
            }
            match src {
                Some(src) => exec(py, src, filename, false),
                None => exec(py, &read_stdin(py)?, filename, false),
            }
        });
        match result {
            Ok(()) => 0,
            Err(e) if e.is_instance_of::<PyBrokenPipeError>(py) && reader_gone() => {
                exit(Err(libc::SIGPIPE)) // quietly, as other programs
            }
            Err(e) => match report(py, e) {
                Outcome::Exit(c) | Outcome::Error(c) => c,
                Outcome::Interrupted if interactive => 130,
                Outcome::Interrupted => exit(Err(libc::SIGINT)),
            },
        }
    });
    if interactive { repl::run(false) } else { code }
}

/// Whether nothing reads the output any more: `prsh s.prsh | head`.
fn reader_gone() -> bool {
    let mut out = libc::pollfd {
        fd: 1,
        events: 0,
        revents: 0,
    };
    unsafe { libc::poll(&mut out, 1, 0) > 0 && out.revents & libc::POLLERR != 0 }
}

/// Ends Python (its threads, exit handlers, open files and output), then what still runs, then
/// prsh: with an exit code, or of a signal. That is SIGINT after Ctrl-C, like the command it
/// stopped, so a caller such as a bash loop stops too.
pub fn exit(end: Result<i32, i32>) -> ! {
    Python::attach(|py| {
        if reader_gone()
            && let Ok(sys) = py.import("sys")
        {
            let _ = sys.setattr("stdout", py.None()); // nothing to report
        }
    });
    let ended = unsafe {
        ffi::PyGILState_Ensure();
        ffi::Py_FinalizeEx()
    };
    run::end_all(end.is_ok());
    run::leave_terminal();
    match end {
        Err(signal) => run::die(signal),
        // 120, as Python: its output couldn't be written.
        Ok(code) => std::process::exit(if ended < 0 { 120 } else { code }),
    }
}
