# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project

`prsh` is a shell whose language is Python. The rules users see are in [README.md](README.md). Treat that file as the spec and keep it in sync with behaviour changes.

The owner's design priorities, in order:
- a few simple rules that everything else follows from;
- the least code;
- speed.

README's Performance section is measured by hand with hyperfine (its collapsed block has every shell's scripts): rerun all of it, and update the date and versions, rather than editing one number.

`examples/` holds scripts and completion files for users to copy. The `examples_are_valid` test runs `--check` on all of them, so a syntax change must update them. A completion file that serves several programs is linked under their names (relative symlinks in the same folder, as bash-completion does), and `examples/README.md` lists each file's links: `completion_links_are_listed` checks that list against the links. `example_completions` (in `tests/interactive.rs`) presses Tab with the files that serve many programs (ls, docker, terraform, ansible, flask, sops, ping, python for pydoc), each copied under the name of a fake program in `~/bin` that answers as real ones do: a change to how one of them asks its program goes there too.

`editors/vscode/` is a VS Code extension (`nix build .#vscode` packages it as a `.vsix`): a TextMate grammar (Python's, plus injected prsh rules) and no code. The grammar copies rules from `src/syntax.rs` (what ends a `$word`, `$ @ ~ #` special only at the start of a shell word, `#` comments inside `$(...)`, `$?` only in Python code): change it with them.

`.github/logo.py` draws the README's header, `.github/logo-light.svg` and `logo-dark.svg` (its docstring says how to run it): change the script and rerun it rather than editing the SVGs.

When there is a choice, prefer removing a feature or rule over adding one, and say so when proposing something.

`CHANGELOG.md` lists the changes users notice, newest first, one line each, **Breaking** first. Add a line under `## Unreleased` (create it at the top if missing) with every such change; a version bump renames that heading to `## X.Y.Z (date)`. Bump the patch version for fixes, the minor version for features and breaking changes (while below 1.0).

## Commands

- `nix develop`: dev shell with rustup and `python3`, nixpkgs' default Python (its packages are in the binary cache; other versions' build from source). pyo3 links against that Python.
- `cargo build` / `cargo run`, or `cargo build --release`.
- `nix build`: the package (`package.nix`, in nixpkgs' `callPackage` form; `flake.nix` puts it in `overlays.default`, which NixOS configs use to build prsh with their own nixpkgs, and `packages.default` is that overlay's `pkgs.prsh`), built in the sandbox, tests included. Slow for iterating: it rebuilds from scratch. It is `withPackages (ps: [ ])`: the binary behind a `makeBinaryWrapper` that sets `NIX_PYTHONPATH` (a `python3.withPackages` env) and `NIX_PYTHONEXECUTABLE` (else `sys.executable` is whatever `python3` is on `PATH`). Nix's `sitecustomize` reads both and removes them from the environment. `postInstall` makes the man page (`man prsh`) from README.md with pandoc and `man.lua`, which drops the HTML header (raw HTML), keeps only the text of relative links (and the address of web links), and drops the Installation, Performance, Project status and Building from source sections, adds NAME, makes `##` headings its sections, and turns lists whose items all start with `**Term:**` (and the syntax table) into tagged paragraphs: keep that form in the README, and check `man -l` on the result after changing its structure. A flake only sees files git tracks: `git add` new ones before `nix build`, or the build (`examples_are_valid` included) misses them.
- `cargo test`: everything. Every behaviour detail gets a test, including each edge case first checked by hand; check that a new test fails when the behaviour it covers is broken. `tests/README.md` says what each test checks, and what isn't tested: update it with the tests. Run it inside `nix develop` so it links the flake's Python. Run one test with `cargo test <name>`, e.g. `cargo test pipes_and_redirections`.
  - Unit tests in `src/syntax.rs` (translator, shell parser, error columns) and `src/complete.rs` (completion context, quoting, file kinds, prsh's options against its usage).
  - `tests/scripts.rs` runs the real binary (mostly `prsh -c`, also script files, `.prsh` modules and `--check`) in a fresh directory, which is also `HOME`, and checks stdout, stderr and the exit code. Add a case here for any behaviour change.
  - `tests/interactive.rs` drives the REPL through a pseudo-terminal (`forkpty`; `Pty::spawn` takes prsh's arguments, `ready` waits for the first prompt): prompt (and `sys.ps1`/`sys.ps2`), multi-line blocks, paste, Ctrl-C/Ctrl-Z/fg, background jobs, `.prshrc`, editing keys, Ctrl-R, history, completion (and completion files) and shell mode (Ctrl-X). Its `expect()` waits for text in output with escape sequences stripped (`raw` keeps them, for colors). `send()` types only once the terminal is in raw mode, that is, once the line editor reads: typed in cooked mode, before the next prompt (a slow machine), Ctrl-U, Ctrl-R or Ctrl-D would be the kernel's. `send_now()` is for keys meant for a running command (Ctrl-C to `sleep`). To check the tests against a slow machine, add a sleep before `read_line` in `repl.rs` for a run. An `expect()` matches the first occurrence after the last match, so wait for output that a step itself prints, not for text an earlier step already printed. A nested prsh (`p.line("$(<prsh bin>)")`) reads the keys sent before it exits, and its prompt can look like the outer one: wait for the outer prompt before typing to it. Never run prsh by hand with the real `HOME`: it would write to the user's `~/.prsh_history`.
- `cargo fmt` and `cargo clippy --all-targets`. Keep clippy at zero warnings.
- **Versions:** the flake pins nixpkgs and uses its `python3`. pyo3's newest release decides the newest Python it can link (check `max:` in pyo3-ffi's `build.rs`). libc stays on the stable 0.2 series.

## Architecture

Three steps, across three source files:

1. **`src/syntax.rs` (before running):** `translate()` rewrites prsh source into Python, keeping every line on the same line number so tracebacks point at the user's code.
   - `$word` / `$(...)` (and `$?word` / `$?(...)`) become `__prsh_sh__(mode, "shell text", slot0, slot1, ...)`.
   - `${NAME}` becomes `__prsh_env__["NAME"]`. Assignment and `+=` therefore work through normal Python subscripting; assigning `None` unsets.
   - `mode` is `RUN` (the command is a whole statement: output goes to the terminal), `CAPTURE` (its value is used: stdout is returned), `BACKGROUND` (trailing `&`, as a statement or a value: returns the job, a `run::Handle`) or `STATUS` (`$?`: returns `True` or `False`, output on the terminal).
   - Slots are the Python expressions inside the block (`@name`, `@(expr)`, nested `$...`), in order of appearance.
   - The same shell parser (`Sc::shell`) runs again at run time on the shell text (`parse()`), and reads the slot values from Python in the same order. That's why the translator emits the raw text and never a serialized AST.
2. **Python** runs the translated code in `__main__`, so ordering, loops and the values of slots come from normal Python evaluation.
3. **`src/run.rs` (when Python reaches the call):** `__prsh_sh__` does the shell work:
   - expands words (globs via the `glob` crate, `~`, env vars, list splatting);
   - opens redirections and wires pipes (`std::io::pipe`);
   - spawns with `std::process::Command`;
   - waits with raw `libc::waitpid`, with the GIL released (`py.detach`); a pipeline that doesn't finish in the foreground (`&`, or stopped by Ctrl-Z) goes in `JOBS`, one table for every case, with each process's status once collected: `reap_jobs` collects them (`WNOHANG`, those pids only: never `waitpid(-1)`, which could take the status of another thread's command or of Python's `subprocess`) before each command and each prompt. A job has a number only under job control (the interactive shell, not in a completion file). Those without one (scripts, completion files) are only kept until they end, so they don't stay as zombies. A job is an `Arc<Mutex<Job>>`, shared with its `Handle` (`pid`, `running`, `wait()`, `kill()`): `wait_job` waits without the lock, and if `reap_jobs` collected a pid first, it finds the status stored. `wait()` never touches the terminal, and gives up on `EINTR` so `check_signals` can raise `KeyboardInterrupt`;
   - turns statuses into `ShellError` / `KeyboardInterrupt`, with pipefail semantics, except that death by SIGPIPE is never a failure (its reader stopped). For `STATUS`, `status()` turns a `ShellError` from the wait into `False` (one from spawning still raises);
   - implements the builtins (`cd`, `jobs`, `fg`, `bg`), which run inside prsh: not in a pipeline, not with `&`.

`src/main.rs`:
- starts Python itself (not pyo3's `auto-initialize`) with `Py_InitializeFromConfig`: Python's default config, so Python owns SIGINT and Ctrl-C raises `KeyboardInterrupt`, but with `code_debug_ranges = 0`, since columns in translated code don't match the user's line (tracebacks show the line without `^^^` markers);
- installs `ShellError`, `__prsh_sh__`, `__prsh_env__` and `__prsh_compile__` into the `builtins` module;
- adds an import hook (`IMPORT_PRSH`, a few lines of Python) so `import name` finds `name.prsh` after `name.py`, compiled by `__prsh_compile__` and never cached in `__pycache__`;
- compiles the prompt's input as one `_ast.Interactive` block in `"single"` mode, so each expression line shows its value, in a paste too (the value of `$(cmd &)` is its job, `[1] 4242`);
- handles scripts, `-c`, stdin, and `--check` / `--translate` (translate and compile without running; the latter prints the Python for linters, and stops quietly when its reader does);
- reads `-x` (sets `run::TRACE`: `sh()` prints each pipeline, expanded and quoted, after flushing Python) `-i` (`run_script` then calls `repl::run(false)`: no `~/.prshrc`, `sys.argv` kept; Ctrl-C in the script doesn't kill prsh) and `--no-completions` (clears `complete::FILES`) before the rest;
- maps exceptions to exit codes (an uncaught `ShellError` exits with its `.code`); an uncaught `KeyboardInterrupt` prints nothing, and a script then kills itself with SIGINT so callers (a bash loop) stop too. Every exit goes through `exit()` (`.prshrc`'s too), which runs `atexit` functions and flushes Python's output.

`src/repl.rs` is the REPL, on reedline (emacs keys):
- Enter: the key is bound to `ExecuteHostCommand`, so `read_line` returns `Signal::HostCommand` with the editor suspended, and `enter()` decides. If `unfinished()` (open bracket or quote, a line ending with `:` that `codeop` says can continue, or an indented last line; a blank last line always runs), it adds a line after the cursor's, with its indentation, and `read_line` resumes. Otherwise it trims the buffer and sets `with_immediately_accept(true)`, so the next `read_line` submits it and reedline saves it to history. There is no `Validator`;
- Enter is `UntilFound[MenuAccept, HistoryHintComplete, ExecuteHostCommand]`: during Ctrl-R, reedline takes the match on `HistoryHintComplete` as on Enter, and elsewhere that event does nothing (there are no hints). reedline 0.54 applies `Multiple` during the search, so Ctrl-X (`Multiple[Esc, ExecuteHostCommand]`) leaves it as Esc does, then switches the line;
- completion is in `src/complete.rs`, shown in a `ColumnarMenu`; errors of completion files go through reedline's `ExternalPrinter` (`complete::ERRORS`), printed above the line right after the key (the poll interval is an hour, so an idle shell never wakes up);
- `HOME` unset or relative: no `.prshrc` and a history in memory only, never the current folder's files;
- history: `FileBackedHistory` only writes the file when dropped, so `run` calls `sync_history()` after each command;
- Ctrl-X (shell mode) is also an `ExecuteHostCommand`: `run` flips the mode and `ShellPrompt.shell`, whose `render_prompt_left` draws the space that ends `ps1` as a red dot; each new prompt then starts with `$()`, the cursor inside. The REPL starts in shell mode. Ctrl-X also trims the cursor's line, keeping a block line's indentation (`switch_line`): a line that `syntax::command` says is one command (`$(` and `)` around anything, or `$` and no space outside brackets and quotes) stays into shell mode and is unwrapped out of it; any other line is wrapped into shell mode and stays out of it (`Pty::start` in the tests uses that on the first bare `$()` to leave shell mode). reedline drops the keys that follow a host command in the same burst of input (Enter is safe: a burst ends with it), so tests send such a key with `Pty::host`, which waits until the shell has taken it (reedline then asks twice where the cursor is);
- the prompt is `str(sys.ps1)` when set (`python_prompt`, before each prompt), else `[user@host:dir]@` in green; all of it is the left prompt, with an empty indicator and menu marker so the line never shifts;
- OSC 7 / 133 / title escapes.

`src/complete.rs` is Tab completion:
- `context()` reads the text before the cursor (Python, `$(...)`, quotes, `@(...)`, `|`) and tells a command name, an argument (with the command's earlier words as spans, redirections and their files left out, and whether the word is a redirection's file) or a Python name;
- `@name` and a bare `@` (the session's own names, `own_names()`) are Python names, also in a command;
- `found()` completes an argument from the command's words: prsh's own commands in Rust (`cd` folders, `fg`/`bg` job numbers, `prsh` its `OPTIONS`, which a unit test checks against `USAGE`), else the command's completion file, else files (`files()` with a `Kind`: all, folders, or programs for a command typed as a path; escaped, colored from `LS_COLORS` by the `lscolors` crate, parsed again only when the variable's text changes, as readline's `rl_reparse_colors` does);
- a completion file (`folders()`: the user's, then `XDG_DATA_DIRS`, absolute only) is loaded once per session (`LOADED`, also when there is none, or when it failed) into its own dict, with `prsh_complete` (which calls `found()` again; a file calling itself through it ends in one `RecursionError`) in it; its `complete(words)` is called on every Tab, and its errors are reported once per file (`report_once`). Stopped by Ctrl-C, loading or running, it lists nothing, and a load stopped that way isn't kept;
- reedline calls the completer on Tab and again on every key while the menu is open, even an empty one ("NO RECORDS FOUND", which is what follows a Ctrl-C): a slow file runs again at each key until Esc. reedline has no way for a completer to abort the line, as bash does on Ctrl-C;
- every list is sorted, deduplicated and escaped by `suggestions()`.

## Things that are easy to break

- **Completion files run while reedline holds the terminal in raw mode.** `run::COMPLETING` is set around them: their commands get no job control (no process group, no `tcsetpgrp`, no terminal modes restored, which would drop raw mode), `/dev/null` as stdin and stderr unless redirected, and no `-x` line. `complete::completing` sets `ISIG` around them (only Ctrl-C: `VQUIT` and `VSUSP` disabled) so Ctrl-C raises `KeyboardInterrupt` there, and drops with `check_signals` a SIGINT that came after their last Python line, which would stop the next command. Their commands are in prsh's own process group: with `VSUSP` on, Ctrl-Z would stop them and the shell would wait forever. The kernel drops Ctrl-Z for an orphaned process group, such as a session leader's (a terminal's first shell, and prsh in the test pty), so `ctrl_z_in_a_completion` checks it in a prsh started from prsh. The interactive tests set `XDG_DATA_DIRS` (a relative folder, which must be ignored, then `~/share`) and leave out the system's, so its completion files never leak in.

- **Job control only exists when interactive** (`TERM` in `run.rs` is set by `init_job_control`). Then each pipeline gets its own process group and the terminal via `tcsetpgrp`. The `pre_exec` closure must reset the signals the shell ignores, and only use async-signal-safe libc calls.
- **Children must start with default signals** (`yes | head` must terminate; tests check `SigBlk`/`SigIgn` are 0). Ignored signals are inherited. Python ignores SIGPIPE and SIGXFSZ: `init_python` gives SIGXFSZ its default back, and `Command` resets SIGPIPE in children. `init_python` also resets SIGCHLD, which may arrive ignored from prsh's parent: the kernel would then drop exit statuses.
- **Python's `sys.stdout` is buffered.** `run::flush_python` runs before spawning, so output stays in order when redirected, and after each REPL command, so output without a final newline shows up at once.
- **Environment writes go through `os.environ`** (`env_set`) so Python's cached copy stays in sync. Reads use `std::env::var_os`. Never call `std::env::set_var`.
- **The import hook uses private Python API** (`_frozen_importlib_external`, `_get_supported_file_loaders`) to avoid importing `importlib.machinery` at startup (~0.6 ms). `source_to_code` takes `*_, **__` because 3.15 added an argument. `path_stats` raising `OSError` is what turns off `__pycache__`. Check these when moving to a new Python.
- **f-strings are opaque to the translator:** `$` inside `{}` isn't rewritten (a syntax error, as Python sees `$`).
- **Text positions:** Python's columns count characters, so `syntax::line_col` does; cutting a `String` (`display()`) must fall on a character boundary (`floor_char_boundary`), or prsh panics on non-ASCII text.
- **reedline asks the terminal for the cursor position** (`ESC[6n`). The pty harness in `tests/interactive.rs` answers it; without an answer each prompt waits for a timeout.
