mod complete;
mod repl;
mod run;
mod syntax;

use pyo3::exceptions::{PyKeyboardInterrupt, PySyntaxError, PySystemExit};
use pyo3::prelude::*;
use std::ffi::OsString;
use std::io::Write;
use std::sync::atomic::Ordering;

const USAGE: &str = "usage: prsh [-x] [-i] [--no-completions] [FILE | -c CODE | -] [ARG...]
       prsh --check FILE...
       prsh --translate FILE...

With no FILE, -c or -, prsh starts the interactive shell, or runs the script on
stdin if there is no terminal. ${0} is FILE (or -c, -) and ${1}... are the ARGs.

  FILE                 run the script in FILE
  -c CODE              run CODE
  -                    run the script read from stdin
  -x                   print each command to stderr before running it
  -i                   after the script, start the interactive shell
  --no-completions     don't load the programs' completion files for Tab
  --check FILE...      check the scripts for syntax errors without running them
  --translate FILE...  print the Python code the scripts are translated to
  -h, --help           show this help
  -V, --version        show the version";

/// prsh's options, which Tab completes after `prsh`.
const OPTIONS: [&str; 10] = [
    "-x",
    "-i",
    "--no-completions",
    "-c",
    "--check",
    "--translate",
    "-h",
    "--help",
    "-V",
    "--version",
];

fn main() {
    let mut args: Vec<OsString> = std::env::args_os().collect();
    // Options come first: `-x` and `-i`, apart or together (`-xi`), and `--no-completions`.
    let short =
        |a: &str| a.len() > 1 && a.starts_with('-') && a[1..].chars().all(|c| "xi".contains(c));
    let n = args[1..]
        .iter()
        .map(|a| a.to_string_lossy())
        .take_while(|a| short(a) || a == "--no-completions")
        .count();
    let options: Vec<String> = args
        .drain(1..1 + n)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let has = |flag: char| options.iter().any(|o| short(o) && o.contains(flag));
    let interactive = has('i');
    run::TRACE.store(has('x'), Ordering::Relaxed);
    let files = !options.iter().any(|o| o == "--no-completions");
    complete::FILES.store(files, Ordering::Relaxed);
    let arg = |i: usize| args.get(i).map(|a| a.to_string_lossy());
    // `${0}` and the script's arguments, after the options.
    let argv = |name: &str, from: usize| {
        let rest = args.iter().skip(from).cloned();
        std::iter::once(OsString::from(name)).chain(rest).collect()
    };
    match arg(1).as_deref() {
        Some("-h" | "--help") => return println!("{USAGE}"),
        Some("-V" | "--version") => return println!("prsh {}", env!("CARGO_PKG_VERSION")),
        _ => {}
    }
    // Interactive only when it can also draw on the terminal: `x = $prsh` reads a script.
    let terminal = unsafe { libc::isatty(0) == 1 && libc::isatty(1) == 1 };
    if interactive && !terminal {
        std::process::exit(usage_error("-i needs a terminal"));
    }
    init_python();
    let code = match arg(1).as_deref() {
        None if terminal => repl::run(true),
        None | Some("-") => match Python::attach(|py| read_stdin(py).map_err(|e| report(py, e))) {
            Ok(src) => run_script(&src, "<stdin>", argv("-", 2), "", interactive),
            Err(Outcome::Interrupted) => exit(None),
            Err(Outcome::Exit(c) | Outcome::Error(c)) => c,
        },
        Some("-c") => match args.get(2).and_then(|c| c.to_str()) {
            Some(src) => run_script(src, "<string>", argv("-c", 3), "", interactive),
            None => usage_error("-c needs CODE"),
        },
        Some(flag @ ("--check" | "--translate")) if args.len() > 2 => {
            check(flag == "--translate", &args[2..])
        }
        Some(flag @ ("--check" | "--translate")) => usage_error(&format!("{flag} needs FILEs")),
        Some(a) if a.starts_with('-') => usage_error(&format!("unknown option {a}")),
        _ => {
            let path = &args[1];
            match std::fs::read_to_string(path) {
                Ok(src) => {
                    // Absolute, like Python: tracebacks still find the file after a `cd`.
                    let abs = std::path::absolute(path).unwrap_or_else(|_| path.into());
                    let dir = abs
                        .parent()
                        .map(|d| d.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    run_script(
                        &src,
                        &abs.to_string_lossy(),
                        args[1..].to_vec(),
                        &dir,
                        interactive,
                    )
                }
                Err(e) => fail(&format!("prsh: {}: {e}", path.to_string_lossy())),
            }
        }
    };
    exit(Some(code));
}

fn usage_error(msg: &str) -> i32 {
    fail(&format!("prsh: {msg}\n{USAGE}"))
}

/// The script on stdin. Python reads it, so Ctrl-C stops the reading: Rust's `read_to_string`
/// would retry after the signal.
fn read_stdin(py: Python) -> PyResult<String> {
    py.import("sys")?
        .getattr("stdin")?
        .call_method0("read")?
        .extract()
}

fn fail(msg: &str) -> i32 {
    eprintln!("{msg}");
    2
}

/// Starts Python with its signal handlers (Ctrl-C raises KeyboardInterrupt) and adds prsh's
/// names to its builtins, so they work in every module without an import. `import name` also
/// finds `name.prsh`, after `name.py`.
///
/// Python also ignores SIGPIPE and SIGXFSZ. Programs started by the shell would inherit an
/// ignored SIGXFSZ, so it gets its default back; `Command` already resets SIGPIPE in children.
/// So does SIGCHLD, which whatever started prsh may have left ignored: the kernel then drops exit
/// statuses, and a failing command would look like a success.
///
/// Code is compiled without column positions: a translated line is longer than the line the
/// user wrote, so tracebacks would mark the wrong part of it with `^^^`.
fn init_python() {
    use pyo3::ffi;
    unsafe {
        let mut config = std::mem::MaybeUninit::uninit();
        ffi::PyConfig_InitPythonConfig(config.as_mut_ptr());
        let mut config = config.assume_init();
        config.code_debug_ranges = 0;
        let status = ffi::Py_InitializeFromConfig(&config);
        ffi::PyConfig_Clear(&mut config);
        if ffi::PyStatus_Exception(status) != 0 {
            ffi::Py_ExitStatusException(status);
        }
        ffi::PyEval_SaveThread();
        libc::signal(libc::SIGXFSZ, libc::SIG_DFL);
        libc::signal(libc::SIGCHLD, libc::SIG_DFL);
    }
    Python::attach(|py| -> PyResult<()> {
        let b = py.import("builtins")?;
        b.setattr("ShellError", py.get_type::<run::ShellError>())?;
        b.setattr("__prsh_sh__", wrap_pyfunction!(run::sh, py)?)?;
        b.setattr("__prsh_env__", Py::new(py, run::Env)?)?;
        b.setattr("__prsh_compile__", wrap_pyfunction!(compile_module, py)?)?;
        py.run(IMPORT_PRSH, Some(&pyo3::types::PyDict::new(py)), None)
    })
    .expect("prsh: cannot set up Python");
}

/// Teaches `import` the `.prsh` files. Their translation isn't cached in `__pycache__`: a newer
/// prsh could translate them differently.
const IMPORT_PRSH: &std::ffi::CStr = cr#"
import _frozen_importlib_external as m, sys  # importlib's own, already loaded

class PrshLoader(m.SourceFileLoader):
    def source_to_code(self, data, path, *_, **__):
        return __prsh_compile__(data.decode(), path)  # UTF-8, like scripts

    def path_stats(self, path):
        raise OSError  # no modification time: no cache

loaders = m._get_supported_file_loaders() + [(PrshLoader, [".prsh"])]
sys.path_hooks.insert(0, m.FileFinder.path_hook(*loaders))
sys.path_importer_cache.clear()
"#;

/// `__prsh_compile__`: the code of a `.prsh` module, for `IMPORT_PRSH`.
#[pyfunction]
fn compile_module<'py>(py: Python<'py>, src: &str, path: &str) -> PyResult<Bound<'py, PyAny>> {
    Ok(compile(py, src, path, false)?.1)
}

/// Sets `${0}`, `${1}`... and `sys.argv`, and where imports are looked up first.
pub fn set_argv(py: Python, argv: Vec<OsString>, path0: &str) -> PyResult<()> {
    let sys = py.import("sys")?;
    sys.setattr("argv", argv.clone())?;
    sys.getattr("path")?.call_method1("insert", (0, path0))?;
    let _ = run::ARGV.set(argv);
    Ok(())
}

/// `--check`: translates and compiles each file, without running it, and reports the errors.
/// With `print` (`--translate`), also prints the Python, for linters.
fn check(print: bool, files: &[OsString]) -> i32 {
    Python::attach(|py| {
        let mut code = 0;
        for path in files {
            let name = path.to_string_lossy();
            let src = match std::fs::read_to_string(path) {
                Ok(src) => src,
                Err(e) => {
                    code = fail(&format!("prsh: {name}: {e}"));
                    continue;
                }
            };
            match compile(py, &src, &name, false) {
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
pub fn exec(py: Python, src: &str, filename: &str, single: bool) -> PyResult<()> {
    let (_, compiled) = compile(py, src, filename, single)?;
    let globals = py.import("__main__")?.dict();
    py.import("builtins")?
        .call_method1("exec", (compiled, globals))?;
    // A Ctrl-C that Python hasn't raised yet, such as one that stopped the wait of a stream that
    // was left early, at the end of the code, stops this code, not the next.
    py.check_signals()
}

/// Translates prsh code to Python and compiles it, without running it.
pub fn compile<'py>(
    py: Python<'py>,
    src: &str,
    filename: &str,
    single: bool,
) -> PyResult<(String, Bound<'py, PyAny>)> {
    let code = syntax::translate(src).map_err(|e| {
        let (line, col) = syntax::line_col(src, e.pos);
        let text = src.lines().nth(line - 1).unwrap_or("").to_string();
        PySyntaxError::new_err((e.msg, (filename.to_string(), line, col, text)))
    })?;
    let b = py.import("builtins")?;
    let compiled = if single {
        // The prompt shows each expression line's value, also in a paste of several lines:
        // "single" mode takes one statement, so they go in one `Interactive` block, as Python's
        // own prompt does. 0x400 is `PyCF_ONLY_AST`, `_ast` the built-in module behind `ast`.
        b.call_method1("compile", (&code, filename, "exec", 0x400))
            .and_then(|tree| {
                let block = py.import("_ast")?.getattr("Interactive")?;
                b.call_method1(
                    "compile",
                    (block.call1((tree.getattr("body")?,))?, filename, "single"),
                )
            })
    } else {
        b.call_method1("compile", (&code, filename, "exec"))
    };
    let compiled = compiled.inspect_err(|e| show_original_line(py, e, src, &code))?;
    Ok((code, compiled))
}

/// A syntax error found by Python points into the translated code. On a line the translation
/// changed, show the user's line, without a column: counted in the translated line, it would mark
/// the wrong place.
fn show_original_line(py: Python, e: &PyErr, src: &str, code: &str) {
    if !e.is_instance_of::<PySyntaxError>(py) {
        return;
    }
    let v = e.value(py);
    let Some(line) = v
        .getattr("lineno")
        .ok()
        .and_then(|l| l.extract::<usize>().ok())
    else {
        return;
    };
    let original = src.lines().nth(line.saturating_sub(1)).unwrap_or("");
    if code.lines().nth(line.saturating_sub(1)).unwrap_or("") != original {
        let _ = v.setattr("text", original);
        let _ = v.setattr("offset", py.None());
        let _ = v.setattr("end_offset", py.None());
        // Python 3.14+ keeps the source here and prints the line (and typo hints) from it.
        let _ = v.setattr("_metadata", py.None());
    }
}

pub enum Outcome {
    /// `exit()` / `sys.exit()` was called.
    Exit(i32),
    /// An exception was printed; the value is the exit code a script would use.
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
        let code = v.getattr("code").ok();
        return Outcome::Exit(match code {
            Some(c) if c.is_none() => 0,
            Some(c) => c.extract::<i32>().unwrap_or_else(|_| {
                eprintln!("{c}");
                1
            }),
            None => 0,
        });
    }
    let code = if err.is_instance_of::<run::ShellError>(py) {
        v.getattr("code").and_then(|c| c.extract()).unwrap_or(1)
    } else {
        1
    };
    err.display(py);
    Outcome::Error(code)
}

/// With `interactive` (`-i`), the interactive shell follows, whatever happened, in the script's
/// namespace, without `~/.prshrc`.
fn run_script(
    src: &str,
    filename: &str,
    argv: Vec<OsString>,
    path0: &str,
    interactive: bool,
) -> i32 {
    let code = Python::attach(|py| {
        let result = set_argv(py, argv, path0).and_then(|_| {
            if filename != "<string>" && filename != "<stdin>" {
                py.import("__main__")?.setattr("__file__", filename)?;
            }
            exec(py, src, filename, false)
        });
        match result {
            Ok(()) => 0,
            Err(e) => match report(py, e) {
                Outcome::Exit(c) | Outcome::Error(c) => c,
                Outcome::Interrupted if interactive => 130,
                Outcome::Interrupted => exit(None),
            },
        }
    });
    if interactive { repl::run(false) } else { code }
}

/// Runs Python's exit handlers and flushes its output before leaving. `None` is Ctrl-C: prsh then
/// dies of SIGINT like the command it stopped, so a caller such as a bash loop stops too.
pub fn exit(code: Option<i32>) -> ! {
    Python::attach(|py| {
        if let Ok(atexit) = py.import("atexit") {
            let _ = atexit.call_method0("_run_exitfuncs");
        }
        run::flush_python(py);
    });
    if code.is_none() {
        unsafe {
            libc::signal(libc::SIGINT, libc::SIG_DFL);
            libc::kill(libc::getpid(), libc::SIGINT);
        }
    }
    std::process::exit(code.unwrap_or(130))
}
