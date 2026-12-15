# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project

`prsh` is a shell whose language is Python. The rules users see are in [README.md](README.md). Treat that file as the spec and keep it in sync with behaviour changes.

The owner's design priorities, in order:
- a few simple rules that everything else follows from;
- the least code;
- speed.

`editors/vscode/` is a VS Code extension (`nix build .#vscode` packages it as a `.vsix`): a TextMate grammar (Python's, plus injected prsh rules) and no code. The grammar copies rules from `src/syntax.rs` (what ends a `$word`, `$ @ ~ #` special only at the start of a shell word, `#` comments inside `$(...)`): change it with them.

When there is a choice, prefer removing a feature or rule over adding one, and say so when proposing something.

`CHANGELOG.md` lists the changes users notice, newest first, one line each, **Breaking** first. Add a line under `## Unreleased` (create it at the top if missing) with every such change; a version bump renames that heading to `## X.Y.Z (date)`. Bump the patch version for fixes, the minor version for features and breaking changes (while below 1.0).

## Commands

- `nix develop`: dev shell with rustup and `python3`, nixpkgs' default Python (its packages are in the binary cache; other versions' build from source). pyo3 links against that Python.
- `cargo build` / `cargo run`, or `cargo build --release`.
- `nix build`: the package (`package.nix`, in nixpkgs' `callPackage` form; `flake.nix` puts it in `overlays.default`, which NixOS configs use to build prsh with their own nixpkgs, and `packages.default` is that overlay's `pkgs.prsh`), built in the sandbox, tests included. Slow for iterating: it rebuilds from scratch. It is `withPackages (ps: [ ])`: the binary behind a `makeBinaryWrapper` that sets `NIX_PYTHONPATH` (a `python3.withPackages` env) and `NIX_PYTHONEXECUTABLE` (else `sys.executable` is whatever `python3` is on `PATH`). Nix's `sitecustomize` reads both and removes them from the environment.
- `cargo test`: everything. Every behaviour detail gets a test, including each edge case first checked by hand; check that a new test fails when the behaviour it covers is broken. Run it inside `nix develop` so it links the flake's Python. Run one test with `cargo test <name>`, e.g. `cargo test pipes_and_redirections`.
  - Unit tests in `src/syntax.rs` (translator, shell parser) and `src/repl.rs` (completion context).
  - `tests/scripts.rs` runs the real binary (mostly `prsh -c`, also script files, `.prsh` modules and `--check`) in a fresh directory, which is also `HOME`, and checks stdout, stderr and the exit code. Add a case here for any behaviour change.
  - `tests/interactive.rs` drives the REPL through a pseudo-terminal (`forkpty`): prompt (and `sys.ps1`/`sys.ps2`), multi-line blocks, paste, Ctrl-C/Ctrl-Z/fg, background jobs, `.prshrc`, editing keys, Ctrl-R, history, completion and shell mode (Ctrl-X). Its `expect()` waits for text in output with escape sequences stripped. Never run prsh by hand with the real `HOME`: it would write to the user's `~/.prsh_history`.
- `cargo fmt` and `cargo clippy --all-targets`. Keep clippy at zero warnings.
- **Versions:** the flake pins nixpkgs and uses its `python3`. pyo3's newest release decides the newest Python it can link (check `max:` in pyo3-ffi's `build.rs`). libc stays on the stable 0.2 series.

## Architecture

Three steps, across three source files:

1. **`src/syntax.rs` (before running):** `translate()` rewrites prsh source into Python, keeping every line on the same line number so tracebacks point at the user's code.
   - `$word` / `$(...)` become `__prsh_sh__(mode, "shell text", slot0, slot1, ...)`.
   - `${NAME}` becomes `__prsh_env__["NAME"]`. Assignment and `+=` therefore work through normal Python subscripting; assigning `None` unsets.
   - `mode` is `RUN` (the command is a whole statement: output goes to the terminal), `CAPTURE` (its value is used: stdout is returned) or `BACKGROUND` (trailing `&`).
   - Slots are the Python expressions inside the block (`@name`, `@(expr)`, nested `$...`), in order of appearance.
   - The same shell parser (`Sc::shell`) runs again at run time on the shell text (`parse()`), and reads the slot values from Python in the same order. That's why the translator emits the raw text and never a serialized AST.
2. **Python** runs the translated code in `__main__`, so ordering, loops and the values of slots come from normal Python evaluation.
3. **`src/run.rs` (when Python reaches the call):** `__prsh_sh__` does the shell work:
   - expands words (globs via the `glob` crate, `~`, env vars, list splatting);
   - opens redirections and wires pipes (`std::io::pipe`);
   - spawns with `std::process::Command`;
   - waits with raw `libc::waitpid`, with the GIL released (`py.detach`);
   - turns statuses into `ShellError` / `KeyboardInterrupt`, with pipefail semantics, except that death by SIGPIPE is never a failure (its reader stopped);
   - implements the builtins (`cd`, `jobs`, `fg`, `bg`).

`src/main.rs`:
- starts Python itself (not pyo3's `auto-initialize`) with `Py_InitializeFromConfig`: Python's default config, so Python owns SIGINT and Ctrl-C raises `KeyboardInterrupt`, but with `code_debug_ranges = 0`, since columns in translated code don't match the user's line (tracebacks show the line without `^^^` markers);
- installs `ShellError`, `__prsh_sh__`, `__prsh_env__` and `__prsh_compile__` into the `builtins` module;
- adds an import hook (`IMPORT_PRSH`, a few lines of Python) so `import name` finds `name.prsh` after `name.py`, compiled by `__prsh_compile__` and never cached in `__pycache__`;
- handles scripts, `-c`, stdin, and `--check` / `--translate` (translate and compile without running; the latter prints the Python for linters);
- maps exceptions to exit codes (an uncaught `ShellError` exits with its `.code`); an uncaught `KeyboardInterrupt` prints nothing, and a script then kills itself with SIGINT so callers (a bash loop) stop too.

`src/repl.rs` is the REPL, on reedline (emacs keys):
- Enter: the key is bound to `ExecuteHostCommand`, so `read_line` returns `Signal::HostCommand` with the editor suspended, and `enter()` decides. If `unfinished()` (open bracket or quote, a line ending with `:` that `codeop` says can continue, or an indented last line; a blank last line always runs), it adds a line after the cursor's, with its indentation, and `read_line` resumes. Otherwise it trims the buffer and sets `with_immediately_accept(true)`, so the next `read_line` submits it and reedline saves it to history. There is no `Validator`;
- during Ctrl-R, `Multiple` events don't apply, so Enter falls through to reedline's own `Enter` (take the match);
- completion: `context()` decides between command, file (`files()`, with escaping, colored from `LS_COLORS` by the `lscolors` crate) and Python-name completion, shown in a `ColumnarMenu`;
- history: `FileBackedHistory` only writes the file when dropped, so `run` calls `sync_history()` after each command;
- Ctrl-X (shell mode) is also an `ExecuteHostCommand`: `run` flips the mode and `ShellPrompt.shell`, whose `render_prompt_left` draws the space that ends `ps1` as a red dot; each new prompt then starts with `$()`, the cursor inside. The REPL starts in shell mode. Ctrl-X also trims the cursor's line, keeping a block line's indentation (`switch_line`): a line that `syntax::command` says is one command (`$(` and `)` around anything, or `$` and no space outside brackets and quotes) stays into shell mode and is unwrapped out of it; any other line is wrapped into shell mode and stays out of it (`Pty::start` in the tests uses that on the first bare `$()` to leave shell mode). reedline drops the keys that follow a host command in the same burst of input (Enter is safe: a burst ends with it), so tests send such a key with `Pty::host`, which waits until the shell has taken it (reedline then asks twice where the cursor is);
- the prompt is `str(sys.ps1)` when set (`python_prompt`, before each prompt), else `[user@host:dir]@` in green; all of it is the left prompt, with an empty indicator and menu marker so the line never shifts;
- OSC 7 / 133 / title escapes.

## Things that are easy to break

- **Job control only exists when interactive** (`TERM` in `run.rs` is set by `init_job_control`). Then each pipeline gets its own process group and the terminal via `tcsetpgrp`. The `pre_exec` closure must reset the signals the shell ignores, and only use async-signal-safe libc calls.
- **Children must start with default signals** (`yes | head` must terminate; tests check `SigBlk`/`SigIgn` are 0). Ignored signals are inherited. Python ignores SIGPIPE and SIGXFSZ: `init_python` gives SIGXFSZ its default back, and `Command` resets SIGPIPE in children. `init_python` also resets SIGCHLD, which may arrive ignored from prsh's parent: the kernel would then drop exit statuses.
- **Python's `sys.stdout` is buffered.** `run::flush_python` runs before spawning, so output stays in order when redirected, and after each REPL command, so output without a final newline shows up at once.
- **Environment writes go through `os.environ`** (`env_set`) so Python's cached copy stays in sync. Reads use `std::env::var_os`. Never call `std::env::set_var`.
- **The import hook uses private Python API** (`_frozen_importlib_external`, `_get_supported_file_loaders`) to avoid importing `importlib.machinery` at startup (~0.6 ms). `source_to_code` takes `*_, **__` because 3.15 added an argument. `path_stats` raising `OSError` is what turns off `__pycache__`. Check these when moving to a new Python.
- **f-strings are opaque to the translator:** `$` inside `{}` isn't rewritten.
- **reedline asks the terminal for the cursor position** (`ESC[6n`). The pty harness in `tests/interactive.rs` answers it; without an answer each prompt waits for a timeout.
