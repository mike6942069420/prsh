# Changelog

Changes you can notice when using prsh, newest first. **Breaking** marks a change that can make an
existing script behave differently.

## 0.6.0 (2026-12-16)
- The interactive shell starts in shell mode: each new line starts as `$()`, the cursor inside,
  and the prompt's last space is a red dot. Ctrl-X switches it, putting the line in `$()` or
  taking it out. Ctrl-Space (typed `$(`) and the old Ctrl-X (typed `)` and ran the line) are
  removed.
- Enter in an unfinished block adds the new line after the cursor's line, instead of splitting
  that line at the cursor.

## 0.5.0 (2026-12-15)
- Tab: as in bash, a completed command or file is followed by a space (a directory by `/`, a
  Python name by nothing). With several choices, Tab still completes only what they share.

## 0.4.1 (2026-12-15)
- Fixed: started with SIGCHLD ignored (inherited from whatever launched it), prsh lost exit
  statuses, so a failing command looked like a success. SIGCHLD now gets its default back.
- Fixed: a syntax error in a script file, on a line with `$` or `@`, no longer shows a `^` at the
  wrong column.

## 0.4.0 (2026-12-15)
- The prompt can be set, as in Python: `sys.ps1` (a string, or an object whose `__str__` runs
  before each prompt) and `sys.ps2` before continuation lines. If it fails, the traceback is
  printed and the default prompt is used.
- The line no longer shifts by one column when the completion menu opens.

## 0.3.0 (2026-12-14)
- **Breaking:** inside double quotes, only `@(...)` inserts a value. `"@name"` is now plain text,
  so `"me@example.com"` stays as written; write `"@(name)"` to insert a variable.

## 0.2.1 (2026-12-14)
- Install instructions: `cargo install prsh --locked`, or the flake pinned to a release on NixOS.
- Needs Rust 1.95 or newer to build.

## 0.2.0 (2026-12-14)
First release on crates.io.
- A command killed because its reader stopped reading (`yes | head`) is never a failure, wherever
  it is in the pipeline.
- Ctrl-C prints no traceback: the prompt comes back, and a script ends as if killed by Ctrl-C, so
  a bash loop that runs it stops too.
- A background command (`&`) shows its job number only in the interactive shell, not in scripts.
- Command line: `-h`/`--help`, `-V`/`--version`, `prsh - ARGS` (script on stdin, with arguments),
  clear usage errors. The interactive shell starts only when both stdin and stdout are a
  terminal; otherwise `prsh` runs the script on stdin (`$(prsh)` no longer hangs).
- Fixed: `$` commands in a lambda (`f = lambda: $ls`) are captured, not run as statements.
- NixOS: an overlay (`pkgs.prsh`, built with the system's nixpkgs) and `withPackages` to add
  Python packages.
- VS Code extension for `.prsh` files (`nix build .#vscode`).

## 0.1.0 (2026-12-13)
The first version.
- The language: `$` commands, `@` values, `${NAME}`, pipes, redirections, globs, background
  commands, failures as `ShellError` exceptions.
- Scripts, `-c` and stdin, with tracebacks on your own lines; `--check` and `--translate`.
- Importing `.prsh` files as modules.
- The interactive shell: multi-line blocks, completion, history (readable only by you), Ctrl-R,
  Ctrl-Space and Ctrl-X, job control, terminal integration.
- A Nix package, tested in the Nix sandbox.
