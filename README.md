# prsh

> **Disclaimer:** prsh is nearly 100% vibe coded: all of its code was written by an AI (Claude), from my
> instructions. I just wanted something I could quickly start using for my personal use.

prsh (Python + Rust shell, pronounced "psh", /pʃ/) is a shell where the language is Python. Shell
commands are written with `$`, everything else is plain Python, and any valid Python program runs
unchanged.

```python
files = $(ls *.rs)                      # capture a command's output as a str
for f in files.splitlines():
    $(rustfmt @f)                       # run a command, using a Python variable
if "main.rs" in files:
    $(cargo build --release)
$htop                                   # a command without arguments
${EDITOR} = "vim"                       # environment variables
```

## Motivation
- **Bash** is quick and minimal, but its syntax is painful.
- **Xonsh** uses a real language, but it is slow and does too much.

prsh keeps bash's speed and minimalism, with Python for all the logic. The parsing, process
launching and line editing are written in Rust. Python only runs your own code.

## Status
Version 0.6.

- [x] The language: `$` commands, `@` values, `${NAME}`, pipes, redirections, globs, background
  commands, failures as exceptions.
- [x] Scripts, `-c` and stdin, with tracebacks that show your own lines; `--check` and
  `--translate` for build checks and linters.
- [x] The interactive shell: multi-line blocks, completion, history, Ctrl-R, shell mode, job
  control (Ctrl-Z, `fg`, `bg`), terminal integration.
- [x] A Nix package (`nix build`), tested in the Nix sandbox.
- [x] Importing `.prsh` files as modules.
- [x] Syntax highlighting in VS Code.
- [x] Releases: tagged in git and published on crates.io.
- [ ] Daily use as the main interactive shell for a while.
- [ ] A package in nixpkgs.

## Install
- **Any Linux:** `cargo install prsh --locked`. It needs Rust 1.95 or newer, and Python 3.11 or
  newer with its development files (`python3-dev` on Debian and Ubuntu, `python3-devel` on
  Fedora). prsh runs on that Python.
- **NixOS:** add the flake as an input, pinned to a release, and its overlay. `pkgs.prsh` is then
  built with your system's nixpkgs:
  ```nix
  inputs.prsh.url = "github:mike6942069420/prsh/v0.6.0";
  nixpkgs.overlays = [ inputs.prsh.overlays.default ];
  environment.systemPackages = [ pkgs.prsh ];
  ```

## The rules

| Syntax | Meaning |
|---|---|
| `$word` | run a command that has no arguments (no space after `$`). The word ends at a space, at one of `()[]{},:;'"#\|&<>`, or before a method call: `$ls.splitlines()` |
| `$(...)` | run a command or pipeline |
| `${NAME}` | an environment variable: read it, set it with `${NAME} = value`, delete it with `${NAME} = None` |
| `${0}`, `${1}`... | the script's name and arguments |
| `@name`, `@(expr)` | inside a command: insert a Python value |

1. **Output.** If a `$` command is a statement on its own, it writes directly to the terminal, so
   `$htop` and `$(vim f)` work. If its value is used, its stdout is returned as a `str`, without
   the trailing newlines: `x = $(ls)`. Stderr always goes to the terminal. Use `.splitlines()` to
   get lines. The value comes when the command ends: to read the lines of one that keeps running
   (`swaymsg -t subscribe`), use Python's `subprocess.Popen`.
2. **Failure is an exception.** A command that exits with a non-zero status raises `ShellError`,
   which has `.code`, `.cmd` and `.out` (the captured output, if any). A script stops at the first
   failure, and an interactive line stops where it failed. To allow a failure:
   `with suppress(ShellError): $(rm stale.lock)` (`from contextlib import suppress`), or
   `try:` / `except ShellError as e:` to use `e.code`. Pipelines fail if any command fails. A
   command killed because its reader stopped reading isn't a failure: `yes | head`, or
   `prsh s.prsh | head`.
   Tracebacks show the lines you wrote, without Python's `^^^` column markers.
3. **No word splitting.** An inserted value is always exactly one argument, even if it contains
   spaces. The only exception is a list or tuple, which gives one argument per element:
   `$(rm @files)`. `None` is an error. `bytes` are passed as they are. Other values are converted
   with `str()`.
4. **Python decides when.** Each `$...` is rewritten into a function call, and Python runs it when
   it reaches it, with the current values of `@...`: `for i in range(3): $(echo @i)`.

## Inside `$(...)`
- **Words** are separated by spaces. Newlines count as spaces, so a long command can span lines.
- **`'...'`** is fully literal. **`"..."`** is literal except for the forms with brackets,
  `$(...)`, `${NAME}` and `@(...)`, which work anywhere in it: `"mail me@example.com"` stays
  text, `"MONITOR=@(name)"` inserts a value. **`\`** escapes the next character.
- **`$`, `@`, `~` and `#`** are special only at the start of a word, so `ssh me@host`,
  `nix build .#pkg` and `a$b` stay literal. A word that starts with a literal `@` needs quotes:
  `curl -d '@data.json'`.
- **Expansions:** `$word` and `$(...)` inside a command insert that command's output as one
  argument. `~` is the home directory.
- **Globs:** `*`, `?`, `[abc]`, `**`. `*` doesn't match dotfiles. A pattern that matches nothing
  is an error.
- **Pipes and redirections:** `|`, `>`, `>>`, `<`, `2>`, `2>>`, `2>&1`, and `<<< @text` (a
  Python string as stdin). `2>&1` sends stderr wherever stdout goes, whatever the order.
- **Background:** a trailing `&` runs the command in the background. It's only allowed on a
  command that is a statement on its own. The interactive shell shows its job number (`[1] 4242`)
  for `fg`; a script shows nothing.
- **Not supported on purpose:** `;`, `&&` and `||` (use separate `$()` lines, which already stop
  at a failure, and `try`), heredocs, brace expansion, `FOO=1 cmd` (use `$(env FOO=1 cmd)`).

## Builtins
- **`cd`:** `cd` alone goes home, `cd -` goes to the previous directory. It updates `PWD` and
  `OLDPWD`.
- **Job control** (interactive only): Ctrl-Z suspends the running command, `$jobs` lists the
  jobs, `$fg` / `$(fg 2)` resumes one in the foreground, and `$bg` resumes one in the background.
- **Exit** with `exit()` or Ctrl-D. Ctrl-C stops the running command or Python code, without a
  traceback: the prompt comes back, and a script ends as if killed by Ctrl-C, like bash. To clean
  up first, catch `KeyboardInterrupt`.

## Usage
```bash
prsh                      # interactive shell (else, without a terminal, reads a script from stdin)
prsh script.prsh a b      # run a script; works with a #!/usr/bin/env prsh shebang
prsh -c 'code' a b        # run code given on the command line
cmd | prsh - a b          # run the script on stdin, with arguments
prsh --check *.prsh       # check scripts without running them (syntax errors, exit code 1)
prsh --translate s.prsh   # print the Python a script becomes, line for line
prsh -h, --help           # the usage; -V, --version prints the version
```
- **Linters:** `--check` finds syntax errors only. For undefined names and typos, run a Python
  linter on the translated code, telling it about prsh's own names. Line numbers are yours,
  columns are the translated code's:
  ```bash
  prsh --translate s.prsh | PYFLAKES_BUILTINS=__prsh_sh__,__prsh_env__,ShellError pyflakes
  ```
- **Modules:** `import name` also finds `name.prsh`, next to the script or anywhere on
  `sys.path`, so helpers that use `$` can be shared. A `name.py` in the same folder wins.
  `.prsh` modules are translated on each import, never cached in `__pycache__`.
- **Python packages:** on NixOS, pick them where you install prsh:
  `(pkgs.prsh.withPackages (ps: [ ps.requests ]))`. Elsewhere, `pip install --user` with the
  Python prsh was built with.
- **`~/.prshrc`** is run by interactive shells only, in the prompt's namespace. Put your imports
  and helper functions there.
- **The prompt** is `[user@host:dir]@`, unless `sys.ps1` is set, as in Python: its `str()` is
  taken before each prompt, so an object whose `__str__` computes it can show anything. Colors
  are escape sequences in the text. `sys.ps2` goes before continuation lines. If `str()` fails,
  its traceback is printed and the default is used.
  ```python
  import os, sys
  class Prompt:
      def __str__(self):
          return f"\x1b[34m{os.path.basename(os.getcwd())}\x1b[0m> "
  sys.ps1 = Prompt()
  ```
- **History** is saved to `~/.prsh_history` after each command, one entry per line (newlines
  inside a block are written `<\n>`). The file is created readable only by you.
- **Enter** runs what you typed, wherever the cursor is, as soon as it's complete, even a
  one-line block like `for f in $ls.splitlines(): print(f)`. It adds a line instead, after the
  cursor's and indented automatically, when the input isn't finished: an open bracket or quote, a
  line ending with `:`, or an indented line inside a block. An empty line runs the block, typed or
  recalled from history. Pasted text is inserted as it is, and runs on Enter.
- **Tab** completes commands, files (dotfiles included) and Python names. As in bash, a command
  or file gets a space after it once completed, a directory gets `/`, and a Python name nothing.
  With several choices it completes what they share and lists them, files colored like `ls` does
  (from `LS_COLORS`); the arrow keys move through the list, Enter takes one.
- **Shell mode**, on at start, starts each new line as `$()` with the cursor inside, for a
  command; the space that ends the prompt is then a red dot. **Ctrl-X** switches it, and the
  cursor's line with it, trimmed (keeping its indentation in a block). A line that is one command
  (`$(` and `)` around anything, or a `$` with no space after it outside brackets and quotes, like
  `$ls.splitlines()`) stays as it is into shell mode, and comes out of its `$()` or `$` out of
  it; any other line goes in `$()` into shell mode, and stays as it is out of it. So an empty
  line gets `$()` and a bare `$()` goes. Otherwise the `$()` is text like any other (alone, it's
  an error, as in a script).
- **Ctrl-R** searches the history for the text you type. Ctrl-R again goes to older matches,
  Enter puts the match on the line (Enter again runs it, unlike bash), Ctrl-G or Esc cancels.
- **The usual emacs-style keys work:** Ctrl-A/E, Home/End, Ctrl-Left/Right or Alt-B/F,
  Ctrl-W/U/K/Y, Alt-Backspace, Up/Down, Ctrl-L, and Ctrl-Z to undo.
- **Terminal integration:** prsh reports the current directory (OSC 7) and marks each prompt
  (OSC 133), which terminals like foot use to open new windows in the same directory and to jump
  between prompts.
- **VS Code:** `editors/vscode` highlights `.prsh` files, `.prshrc` and `#!… prsh` scripts: the
  commands, `$`, `@`, `${NAME}`, and `;`, `&&`, `||` as errors. To install it:
  ```bash
  nix build .#vscode && code --install-extension result/*.vsix
  ```
- **Don't set `SHELL` to prsh, and don't make it your login shell yet.** Programs such as vim,
  fzf and sshd run `$SHELL -c` with bash syntax. To use prsh in foot, set `shell=prsh` in
  `foot.ini`.

## Building
The Nix flake provides the toolchain and Python (`nix develop`, with nixpkgs' default `python3`), and the package (`nix build`).
```bash
cargo build --release
cargo test        # unit tests, scripts (tests/scripts.rs) and real terminal sessions (tests/interactive.rs)
nix build         # ./result/bin/prsh, built and tested in the Nix sandbox
```

## License
GPLv3. The crates used (pyo3, reedline, lscolors, glob, libc and their dependencies) are compatible with it.
