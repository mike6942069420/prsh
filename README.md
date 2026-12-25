<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/mike6942069420/prsh/main/.github/logo-dark.svg">
    <img alt="prsh: Python as your shell" src="https://raw.githubusercontent.com/mike6942069420/prsh/main/.github/logo-light.svg" width="40%">
  </picture>
</div>

<p align="center">
  <a href="https://crates.io/crates/prsh"><img src="https://img.shields.io/crates/v/prsh?logo=rust&color=orange" alt="crates.io"></a>
  <a href="LICENSE"><img src="https://img.shields.io/crates/l/prsh?logo=gnu&color=blue" alt="License: GPL-3.0"></a>
  <img src="https://img.shields.io/badge/platform-Linux-lightgrey?logo=linux&logoColor=white" alt="Platform: Linux">
  <a href="#nix"><img src="https://img.shields.io/badge/Nix-flake-5277C3?logo=nixos&logoColor=white" alt="Nix flake"></a>
  <a href="#editor-support"><img src="https://vsmarketplacebadges.dev/version-short/mike6942069420.prsh.svg?label=VS%20Code&color=007ACC" alt="VS Code extension"></a>
</p>

<p align="center">
  <a href="#installation">Installation</a> ·
  <a href="#usage">Usage</a> ·
  <a href="#the-language">The language</a> ·
  <a href="#interactive-shell">Interactive shell</a> ·
  <a href="#completion-files">Completion files</a> ·
  <a href="#performance">Performance</a> ·
  <a href="examples">Examples</a>
</p>

prsh (Python + Rust shell, pronounced "psh", /pʃ/) runs shell commands written with `$`, and
everything else as plain Python: any valid Python program runs unchanged.

```python
files = $(ls *.rs)                      # capture a command's output as a str
for f in files.splitlines():
    $(rustfmt @f)                       # run a command, using a Python variable
if "main.rs" in files:
    $(cargo build --release)
$htop                                   # a command without arguments
for line in $(journalctl -f |):         # a running command's lines, as they come
    print(line)
${EDITOR} = "vim"                       # environment variables
```

> [!NOTE]
> prsh is nearly 100% vibe coded: all of its code was written by an AI (Claude), from my
> instructions. I just wanted something I could quickly start using for my personal use.

## Why prsh

- **Bash:** quick and minimal, but its syntax is painful.
- **Xonsh:** a real language, but slow, and it does too much.

prsh keeps bash's speed and minimalism, with Python for all the logic. Parsing, process launching
and line editing are written in Rust, and Python only runs your own code.

- **Python, unchanged:** loops, functions, imports and the whole standard library, with no new
  language to learn. `$` and `@` are the only additions.
- **Safe by default:** a failed command raises an exception, and a value is always exactly one
  argument: no word splitting.
- **Your own lines in tracebacks:** errors point at what you wrote, not at generated code.
- **A real interactive shell:** multi-line editing, Tab completion with per-program completion
  files written in prsh, history search, job control and terminal integration.
- **Fast:** it runs commands as fast as the fastest shells, and
  [script logic several times faster than bash and zsh](#performance). It starts in about 10 ms,
  as Python does.

## Installation

> [!WARNING]
> Don't set `SHELL` to prsh, and don't make it your login shell yet: programs such as vim, fzf
> and sshd run `$SHELL -c` with bash syntax. To use prsh in a terminal, set it as that terminal's
> shell instead (in foot: `shell=prsh` in `foot.ini`).

### Cargo

```bash
cargo install prsh --locked
```

It needs Rust 1.95 or newer, and Python 3.11 or newer with its development files (`python3-dev`
on Debian and Ubuntu, `python3-devel` on Fedora). prsh runs on that Python, so install the Python
packages you want to use in prsh for it, from your distribution (`python3-requests` on Debian and
Ubuntu) or with pip.

### Nix

To try it without installing, on x86_64 Linux with flakes enabled (it is built from source the
first time):

```bash
nix run github:mike6942069420/prsh     # start prsh
nix shell github:mike6942069420/prsh   # or a shell with prsh on PATH
```

On NixOS, add the flake as an input of your system's flake, and its overlay to your
configuration. `pkgs.prsh` is then built with your system's nixpkgs, and `nix flake update prsh`
updates it:

```nix
# flake.nix, which passes `inputs` to the configuration (specialArgs = { inherit inputs; })
inputs.prsh.url = "github:mike6942069420/prsh";
inputs.prsh.inputs.nixpkgs.follows = "nixpkgs";  # its own nixpkgs isn't used

# configuration.nix: { pkgs, inputs, ... }:
nixpkgs.overlays = [ inputs.prsh.overlays.default ];
environment.systemPackages = [ pkgs.prsh ];
```

To use Python packages in prsh, install it with them instead. They come from nixpkgs'
`python3Packages`, and pip isn't needed:

```nix
# configuration.nix
environment.systemPackages = [
  (pkgs.prsh.withPackages (ps: [ ps.requests ps.pyyaml ps.numpy ]))
];
```

After a rebuild, `import numpy` works at the prompt and in scripts. Add a package to the list and
rebuild to get another one. prsh sees only these and the standard library, like any Python on
NixOS. Python packages installed elsewhere on the system aren't visible to it.

The exception is `PYTHONPATH`, which prsh honors. A `nix-shell` or `nix develop` with Python
packages sets it, so prsh started there sees those packages too. That's handy in a project's dev
shell, but it lasts only as long as that shell.

The Nix package also installs this documentation as a man page: `man prsh`.

### First steps

For a quick introduction, run the tutor. It teaches the rules one at a time, in prsh itself, with
a task for each:

```bash
curl -O https://raw.githubusercontent.com/mike6942069420/prsh/main/examples/tutor.prsh
prsh -i tutor.prsh
```

## Usage

```bash
prsh                      # the interactive shell (without a terminal: the script on stdin)
prsh script.prsh a b      # run a script; works with a #!/usr/bin/env prsh shebang
prsh -c 'code' a b        # run code given on the command line
cmd | prsh - a b          # run the script on stdin, with arguments
prsh --check *.prsh       # check scripts for syntax errors, without running them
prsh --translate s.prsh   # print the Python a script becomes, line for line
```

`${0}` is the script (or `-c`, `-`), and `${1}`, `${2}`... are its arguments. `sys.argv` holds
them too. Scripts to learn from or start with are in the [`examples`](examples) folder, and
[`tutor.prsh`](examples/tutor.prsh) is a tutor: `prsh -i tutor.prsh`.

### Options

- **`-c CODE`:** run `CODE`.
- **`-x`:** print each command to stderr before it runs, after expansion (globs, `@name`, `~`)
  and with quotes where needed, so you see exactly what runs and where each argument ends:
  `+ git commit -m 'it'\''s done'`, `+ ls a.txt b.txt | grep a > out.txt`. A control character,
  which the terminal would obey, shows as `?`, as in errors.
- **`-i`:** after the script, `-c` or `-`, start the interactive shell in its namespace, whatever
  happened (an error, `exit()`, Ctrl-C), with the script's names and arguments, and without
  `~/.prshrc`: look at a script's state after it fails, or use a file of your own instead of
  `~/.prshrc`. It needs a terminal.
- **`--no-completions`:** don't load the programs' completion files for Tab.
- **`--check FILE...`:** check the scripts for syntax errors without running them.
- **`--translate FILE...`:** print the Python code the scripts are translated to.
- **`-h`, `--help`:** show the usage.
- **`-V`, `--version`:** show the version.

Options come before the rest, apart or together: `prsh -xi script.prsh`.

### Exit status

A script exits with the status given to `exit()`, or 0 when it ends. An uncaught `ShellError`
exits with the failed command's status (127 for a program that isn't found, 126 for one that can't
start), and any other uncaught exception (a syntax error included) with 1. Ctrl-C ends a script as
if it were killed by SIGINT, like bash, so a calling loop stops too. A wrong option or a missing
script exits with 2, and `--check` with 1 if any script has an error.

### Linting

`--check` finds syntax errors only. For undefined names and typos, run a Python linter on the
translated code, telling it about prsh's own names. Line numbers are yours, columns are the
translated code's:

```bash
prsh --translate s.prsh | PYFLAKES_BUILTINS=__prsh_sh__,__prsh_env__,ShellError pyflakes
```

### Modules

`import name` also finds `name.prsh`, next to the script or anywhere on `sys.path`, so helpers that
use `$` can be shared. A `name.py` in the same folder wins. `.prsh` modules are translated on each
import, never cached in `__pycache__`.

A script's own folder comes first on `sys.path`, as in Python. Without a script file (the prompt,
`-c`, stdin), the current folder comes last, so a `random.py` that happens to be there never replaces
Python's.

Since Python 3.14, `multiprocessing` and `ProcessPoolExecutor` start processes that read the script
again, as plain Python. In a `.prsh` script, call `multiprocessing.set_start_method("fork")` first.

## The language

| Syntax | Meaning |
|---|---|
| `$word` | run a command that has no arguments (no space after `$`) |
| `$(...)` | run a command or pipeline |
| `$?word`, `$?(...)` | run it and give whether it succeeded: `True` or `False` |
| `$(... \|)` | run it and give its output's lines as they come: `for line in $(cmd \|):` |
| `${NAME}` | an environment variable: read it, set it with `${NAME} = value`, delete it with `${NAME} = None` |
| `${0}`, `${1}`... | the script's name and arguments |
| `@name`, `@(expr)` | inside a command: insert a Python value |

A `$word` ends at a space, at one of ``()[]{},:;'"#|&<>``, or before a method call:
`$ls.splitlines()`.

### Example

```python
#!/usr/bin/env prsh
# backup.prsh REPO: archives REPO's Python files in ~/backups, then pushes REPO.
import sys

repo = ${1}                                          # the script's first argument
${TZ} = "UTC"                                        # set for the commands that follow
day = $(date +%F)                                    # a command's output, as a str
archive = ${HOME} + f"/backups/{day}.tgz"            # read an environment variable
files = $(git -C @repo ls-files '*.py').splitlines() # its lines
$(mkdir -p ~/backups)                                # ~ is the home directory
$(tar czf @archive -C @repo @files)                  # @name: one argument; a list: one each
$(tar tzf @archive | wc -l)                          # a pipeline, output on the terminal
try:
    $(git -C @repo push)
except ShellError as e:                              # a failed command raises ShellError
    print(f"push failed with status {e.code}", file=sys.stderr)
$?(rm @(archive).old)                                # @(expr) in a word. $?: no ShellError
print("done by", $whoami)                            # a command without arguments
```

### Rules

1. **Output.** If a `$` command is a statement on its own, it writes directly to the terminal, so
   `$htop` and `$(vim f)` work. If its value is used, its stdout is returned as a `str`, without
   the trailing newlines: `x = $(ls)`. Stderr always goes to the terminal. Use `.splitlines()` to
   get lines. The value comes when the command ends. To read the lines of one that keeps running
   (`swaymsg -t subscribe`) as they come, end it with `|`, as in **Streams** below.
2. **Failure is an exception.** A command that exits with a non-zero status raises `ShellError`,
   which has `.code`, `.cmd` and `.out` (the captured output, if any). A script stops at the first
   failure, and an interactive line stops where it failed. To test a command instead, write `$?`.
   It runs the command, with its output on the terminal, and gives `True` if it succeeded and
   `False` if not: `if $?(grep -q x f):`, or `$?(rm stale.lock)` when a failure doesn't matter. A
   command that can't start (not found, a redirection's missing file) still raises, and so does
   Ctrl-C. For the status, use `try:` / `except ShellError as e:` and `e.code`. Pipelines fail if
   any command fails. A command killed because its reader stopped reading isn't a failure:
   `yes | head`, or `prsh s.prsh | head`. Tracebacks show the lines you wrote, without Python's
   `^^^` column markers.
3. **No word splitting.** An inserted value is always exactly one argument, even if it contains
   spaces. The only exception is what a `for` can loop over, other than text: a list, a set, a
   generator... It gives one argument per element: `$(rm @files)`,
   `$(rm @(f for f in files if f != "a"))`. `None` is an error. `bytes` are passed as they are.
   Other values are converted with `str()`. `${NAME} = value` converts it the same way.
4. **Python decides when.** Each `$...` is rewritten into a function call, and Python runs it when
   it reaches it, with the current values of `@...`: `for i in range(3): $(echo @i)`. This doesn't
   apply inside an f-string's `{}`, which stays Python's: `f"{${0}}"` and `f"{$(date)}"` are
   syntax errors. Put the value in a variable first, or use `sys.argv[0]`.

### Inside `$(...)`

- **Words:** separated by spaces. Newlines count as spaces, so a long command can span lines.
- **Values:** `@(...)`, `${NAME}` and `$(...)` (a command's output) work anywhere in a word, quoted
  or not, since you see where they end: `mv @f @(f).bak`, `--prefix=${HOME}/x`, `"by @(name)"`.
  A list must be a word of its own.
- **Special characters:** `@name`, `$word`, `~` (the home directory) and `#` (a comment) are special
  only at the start of a word, so `ssh me@host`, `nix build .#pkg` and `a$b` stay literal. A word
  that starts with a literal `@` needs quotes: `curl -d '@data.json'`. `$?` is only for Python code.
- **Quotes:** `'...'` is fully literal. `"..."` is too, except for the values above and a `\` before
  `"`, `\`, `$` or `@`. Outside quotes, `\` escapes any character.
- **Globs:** `*`, `?`, `[abc]` and `**` (any number of folders, but not hidden ones or links to
  folders). `dir/**` gives `dir/` itself and the files too. `*` doesn't match dotfiles, `.*` does. A
  pattern that matches nothing is an error. A `[` that nothing closes is plain text:
  `$?([ -f x ])`.
- **Pipes and redirections:** `|`, `>`, `>>`, `<`, `2>`, `2>>`, `2>&1`, and `<<< @text` (a Python
  string as stdin). `1>` is `>`. `2>&1` sends stderr wherever stdout goes, whatever the order.
- **Background:** a trailing `&` runs the command in the background, with its output on the
  terminal, and gives its job: `job = $(server &)`. Its stdin is empty unless you redirect it.
  `job.pid` is its process ID (a pipeline's last command's, as bash's `$!`), and `job.running` tells
  whether it still runs. `job.wait()` waits for it, and raises `ShellError` if it failed, as any
  command does. `job.kill()` ends it, and at the prompt also what it started. To run several at
  once: `jobs = [$(gzip @f &) for f in files]`, then `job.wait()` for each. A job that nothing waits
  for still runs, even after the script ends. At the prompt, a job shows its number for `fg`,
  `[1] 4242`, and a later prompt says how it ended. A command inside another command can't end
  with `&`.
- **Streams:** a trailing `|` gives the output to Python line by line, as it comes:
  `for line in $(swaymsg -t subscribe '["output"]' |):`. The command starts at once. Each line
  is a `str` without its `\n` or `\r\n` (a lone `\r` doesn't end a line), decoded as `$(...)`
  decodes, blank lines included. Its stdin is empty unless you redirect it. If it fails,
  `ShellError` comes after its last line. Leaving the loop early (`break`, an exception, Ctrl-C),
  or dropping the value, ends the command with SIGTERM, and prsh waits for it to end. At the
  prompt it runs without a terminal, in a session of its own. A program that would ask something
  there, as `sudo` does for a password, fails at once instead of waiting (run `sudo -v` first).
  Ctrl-C reaches prsh, which ends the command with what it started, and it never shows in
  `jobs`. Alone on its line, or inside another command, it is an error. Many programs hold back
  their output when it goes to a pipe rather than a terminal, so lines may come late or in
  bunches. `stdbuf -oL cmd` fixes that for most, or the program's own option:
  `grep --line-buffered`, `python3 -u`.
- **Not supported, on purpose:** `;`, `&&` and `||` (use separate `$()` lines, which already stop
  at a failure, and `if not $?(...)`), heredocs, brace expansion, and `FOO=1 cmd` (use
  `$(env FOO=1 cmd)`).

### Builtins

They run inside prsh, so they can't be used in a pipeline, be redirected, or end with `&` or `|`.

- **`cd`:** `cd` alone goes home, `cd -` goes to the previous directory. It updates `PWD`, which prsh
  also sets as it starts, and `OLDPWD`.
- **`jobs`, `fg`, `bg`:** in the interactive shell, Ctrl-Z suspends the running command, and the rest
  of what you typed doesn't run, as after Ctrl-C. `$jobs` lists the jobs, `running` or `stopped`,
  `$fg` / `$(fg 2)` resumes one in the foreground, and `$bg` resumes one in the background. There, a
  command that another thread or a forked process runs has an empty stdin, and Ctrl-Z does nothing
  to it.
- **`exit`:** ends the shell, or the script, as Python's `exit()` does. `$(exit 3)` ends it with
  status 3.

At the prompt, Ctrl-D on an empty line leaves too (after Ctrl-X in **shell mode**, whose line has
`$()`). If there are jobs left, the first Ctrl-D only says so, and a second one leaves. Ctrl-C stops
the running command or Python code, without a traceback: the prompt comes back, and a script ends as
if killed by Ctrl-C, like bash. To clean up first, catch `KeyboardInterrupt`.

## Interactive shell

### Editing

- **Enter:** runs what you typed, wherever the cursor is, as soon as it's complete, even a
  one-line block like `for f in $ls.splitlines(): print(f)`. It adds a line instead, after the
  cursor's and indented automatically, when the input isn't finished: an open bracket or quote, a
  line ending with `:`, or an indented line inside a block. Inside a command (an open quote, a final
  `\`), it breaks the line at the cursor. An empty line runs the block, typed or recalled from
  history. Pasted text is inserted as it is, and runs on Enter. As in Python's prompt, each line
  that is an expression shows its value, in a paste too: `2 + 2` shows `4`, and `$(cmd &)` its job,
  `[1] 4242`.
- **Shell mode:** on at start, it starts each new line as `$()` with the cursor inside, for a
  command. The space that ends the prompt is then a red dot. Ctrl-X switches it, and the cursor's
  line with it, trimmed (keeping its indentation in a block). A line that is one command (`$(` and
  `)` around anything, or a `$` with no space after it outside brackets and quotes, like
  `$ls.splitlines()`) stays as it is into shell mode, and comes out of its `$()` or `$` out of it.
  Any other line goes in `$()` into shell mode, and stays as it is out of it. So an empty line
  gets `$()` and a bare `$()` goes. Otherwise the `$()` is text like any other (alone, it's an
  error, as in a script).
- **Ctrl-R:** searches the history for the text you type. Ctrl-R again goes to older matches,
  Enter puts the match on the line (Enter again runs it, unlike bash), and Ctrl-G or Esc cancels.
- **Alt-.:** puts the last word of the last command at the cursor, as written, quotes included. So
  after `$(mkdir new-folder)`, typing `$(cd ` and Alt-. gives `$(cd new-folder`. Pressed again, it
  puts the last word of the command before in its place. Only a line that is one command (as for
  Ctrl-X) counts, so Python lines are skipped, and the `&` or `|` that ends a command isn't a word.
- **Other keys:** the usual emacs-style ones: Ctrl-A/E, Home/End, Ctrl-Left/Right or Alt-B/F,
  Ctrl-W/U/K/Y, Alt-Backspace, Up/Down, Ctrl-L, and Ctrl-Z to undo.

### Completion

Tab completes commands, files (dotfiles included) and Python names, also after `@` (a bare `@`
lists your own names) and in `@(...)` in a command. It completes only folders and programs for a
command typed as a path (`./ru`), only folders after `cd`, job numbers after `fg` and `bg`, and
its options after `prsh`. As in bash, a word of a command (`@name` included) gets a space after it
once completed, unless it ends with `/` (a folder), `=` or `:` (`host:` for scp). Python names
elsewhere get nothing.
With several choices, Tab completes what they share and lists them, sorted, with files colored as
`ls` does (from `LS_COLORS`). The arrow keys move through the list, and Enter takes one. Esc
closes it, and Ctrl-G closes it and gives back the line as it was before Tab.

### Completion files

A completion file teaches Tab a program's own words: `git.prsh` completes what follows `git`.

```python
# ~/.config/prsh/completions/git.prsh
def complete(words):
    if len(words) == 2:
        return ["add", "checkout", "commit", "push", "status"]
    if words[1] == "checkout":
        return $(git branch --format='%(refname:short)').splitlines()
```

- **Where:** in `~/.config/prsh/completions/` (`$XDG_CONFIG_HOME`), then in `prsh/completions/`
  in each folder of `$XDG_DATA_DIRS` (such as `/usr/share`), where packages can put theirs. It is
  never looked for relative to the current folder.
- **What it does:** it is loaded at its first Tab, in a namespace of its own, and defines
  `complete(words)`. That gets the words of the command up to the cursor, unquoted, the last one
  being the word typed (`""` after a space), without redirections (whose file Tab completes as a
  file). It returns the words that may come there (any iterable), or `None` for files. Tab keeps
  those that start with the word typed, and quotes them where needed.
- **When it runs:** on every Tab, and on every key while the list is shown. Ctrl-C stops it (a
  command or a loop that takes too long) and lists nothing, and Esc closes the list. Reload the shell
  to see a change to a file.
- **Other commands:** `prsh_complete(words)` completes `words` as a command line of its own, as Tab
  would, so a command that runs another takes its completion: `sudo.prsh` is
  `def complete(words): return prsh_complete(words[1:])`.
- **Errors:** an error in the file shows its traceback once, above the line, and Tab completes
  files instead. Commands run there get no terminal: no input, their error messages dropped (a
  failure still raises `ShellError`), and they aren't shown by `-x`.

`--no-completions` loads none. The [`examples/completions`](examples/completions) folder has
files for about 830 programs, from ls, find and scp to apt, pip, tmux and terraform. Many share
one file, linked under their names as in bash-completion: `ls.prsh` reads the options of most
programs from their `--help`, and `docker.prsh` asks any program written with Go's cobra library
(`ansible.prsh`, `flask.prsh` and `sops.prsh` do the same for argcomplete, click and urfave/cli).

### Configuration

- **`~/.prshrc`:** run by interactive shells only, in the prompt's namespace. Put your imports and
  helper functions there. Without `HOME` (or with a relative one), there is none, and the history
  is kept in memory only.
- **History:** saved to `~/.prsh_history` after each command, one entry per line (newlines inside
  a block are written `<\n>`). The file is created readable only by you. When it can't be read or
  written, or `~/.prshrc` can't be read, the shell says so and starts anyway.
- **Prompt:** `[user@host:dir]@`, unless `sys.ps1` is set, as in Python. Its `str()` is taken
  before each prompt, so an object whose `__str__` computes it can show anything. Colors are
  escape sequences in the text. `sys.ps2` goes before continuation lines. If `str()` fails, its
  traceback is printed and the default is used:

  ```python
  import os, sys
  class Prompt:
      def __str__(self):
          return f"\x1b[34m{os.path.basename(os.getcwd())}\x1b[0m> "
  sys.ps1 = Prompt()
  ```

- **Terminal integration:** prsh reports the current directory (OSC 7) and marks where each prompt
  starts, and where a command's output starts and ends (OSC 133). Terminals like foot use that to
  open new windows in the same directory, to jump between prompts and to copy the last command's
  output.

## Files

- **`~/.prshrc`:** run when the interactive shell starts.
- **`~/.prsh_history`:** the interactive shell's history.
- **`~/.config/prsh/completions/NAME.prsh`:** your completion file for the command `NAME`.
- **`$XDG_DATA_DIRS/prsh/completions/NAME.prsh`:** a package's completion file for `NAME`.

## Editor support

The prsh extension highlights `.prsh` files, `.prshrc` and `#!… prsh` scripts: the commands, `$`,
`@`, `${NAME}`, and `;`, `&&`, `||` as errors. Install it in VS Code from the
[Visual Studio Marketplace](https://marketplace.visualstudio.com/items?itemName=mike6942069420.prsh),
or in VSCodium from [Open VSX](https://open-vsx.org/extension/mike6942069420/prsh):

```bash
code --install-extension mike6942069420.prsh     # VS Code
codium --install-extension mike6942069420.prsh   # VSCodium
```

Its source is in [`editors/vscode`](editors/vscode). To build it with Nix instead (flakes
enabled), and install the `.vsix` it makes:

```bash
nix build github:mike6942069420/prsh#vscode   # or `nix build .#vscode` in a clone
code --install-extension result/*.vsix         # or codium
```

## How it works

prsh runs a script in three steps.

1. **Translation:** prsh rewrites each `$` command into a call to a Python function, line for
   line, and leaves the rest as it is. `prsh --translate` shows the result:

   ```python
   files = __prsh_sh__(1, "ls *.rs")
   for f in files.splitlines():
       __prsh_sh__(0, "rustfmt @f", f)
   __prsh_env__["EDITOR"] = "vim"
   ```

2. **Python** runs that code, so loops, conditions and the value of `@f` are plain Python.
3. **Rust** does the shell's work when Python reaches a command. It expands globs and `~`, opens
   redirections, connects pipes, starts the programs, waits for them, and turns a failure into
   `ShellError`.

That's why any Python program runs unchanged, and why tracebacks show your own line numbers. It's
also why `$` can't be used inside an f-string's `{}`: Python reads those, and prsh doesn't rewrite
them. And prsh is as fast as Python, because no extra interpreter sits in between.

## Performance

prsh starts like Python, runs commands nearly as fast as the fastest shells, and runs script logic
at Python's speed: several times faster than bash and zsh.

| Shell | Startup | 1,000 commands | Loop | Output | Memory |
|---|--:|--:|--:|--:|--:|
| **prsh 0.12** | **10 ms** | **298 ms** | **19 ms** | **24 ms** | **13 MiB** |
| dash 0.5.13 | 0.4 ms | 284 ms | 80 ms | 84 ms | 2.6 MiB |
| bash 5.3 | 1.1 ms | 352 ms | 136 ms | 459 ms | 4.1 MiB |
| zsh 5.9 | 1.7 ms | 377 ms | 54 ms | 354 ms | 4.3 MiB |
| fish 4.9 | 1.0 ms | 290 ms | 1,261 ms | 2,494 ms | 8.4 MiB |
| nushell 0.117 | 6.7 ms | 418 ms | 75 ms | 49 ms | 32 MiB |
| xonsh 0.25 | 113 ms | 7,003 ms | 120 ms | 159 ms | 45 MiB |
| PowerShell 7.7 | 60 ms | 486 ms | 197 ms | 842 ms | 87 MiB |
| Python 3.14 (reference) | 9.0 ms | 307 ms | 18 ms | 29 ms | 12 MiB |

- **Startup:** running an empty command, from launch to exit.
- **1,000 commands:** running the `true` program 1,000 times.
- **Loop:** 100,000 rounds of integer arithmetic.
- **Output:** adding up the 200,000 lines that `seq 200000` prints, in the shell's own language.
- **Memory:** the most memory the shell uses to start.

Each time is a whole run, startup included, and the mean of 5 to 40 runs with
[hyperfine](https://github.com/sharkdp/hyperfine) 2.0. They were measured on an AMD Ryzen AI 9 HX
370 laptop on AC power, under NixOS, with nixpkgs' version of each shell, on 2026-12-25. Each run
was pinned to the processor's 8 fast threads. Its other 16 are slower Zen 5c cores, which made the
times vary from run to run. Python isn't a shell: it is the same work in plain `python3`, with
`subprocess` for the commands.

Startup is where prsh loses: about 9 ms more than bash, which is Python starting. You won't
notice it at a prompt, but a prsh script that another program runs thousands of times will.

Nearly all of the time is Python's and the kernel's, so every release measures about the same. Since
0.11, a script takes about 1 ms more, all of it at its end: it ends as Python does, which saves the
files left open and waits for the threads.

<details>
<summary>Every version</summary>

Each built from its tag with `nix build`, with the same Python 3.14, and measured on 2026-12-25 as
above.

| Version | Startup | 1,000 commands | Loop | Output | Memory |
|---|--:|--:|--:|--:|--:|
| 0.12.0 | 10.3 ms | 296 ms | 18.7 ms | 24.0 ms | 13.3 MiB |
| 0.11.0 | 10.1 ms | 294 ms | 19.1 ms | 23.8 ms | 13.2 MiB |
| 0.10.0 | 9.1 ms | 293 ms | 18.3 ms | 23.3 ms | 13.5 MiB |
| 0.9.0 | 9.4 ms | 292 ms | 18.5 ms | 23.5 ms | 13.4 MiB |
| 0.8.0 | 9.1 ms | 293 ms | 18.6 ms | 23.8 ms | 13.4 MiB |
| 0.7.1 | 9.1 ms | 294 ms | 18.1 ms | 23.2 ms | 13.4 MiB |
| 0.7.0 | 9.3 ms | 292 ms | 18.2 ms | 23.5 ms | 13.3 MiB |
| 0.6.0 | 9.3 ms | 293 ms | 18.6 ms | 24.1 ms | 13.3 MiB |
| 0.5.0 | 9.3 ms | 295 ms | 18.3 ms | 23.7 ms | 13.3 MiB |
| 0.4.1 | 9.3 ms | 295 ms | 18.5 ms | 23.2 ms | 13.3 MiB |
| 0.4.0 | 9.1 ms | 294 ms | 18.4 ms | 23.1 ms | 13.3 MiB |
| 0.3.0 | 8.9 ms | 296 ms | 18.3 ms | 23.3 ms | 13.2 MiB |
| 0.2.1 | 9.1 ms | 295 ms | 18.4 ms | 23.7 ms | 13.4 MiB |
| 0.2.0 | 9.2 ms | 296 ms | 18.6 ms | 23.2 ms | 13.4 MiB |
| 0.1.0 | 9.1 ms | 295 ms | 18.3 ms | 23.0 ms | 13.4 MiB |

</details>

<details>
<summary>How to reproduce</summary>

Each task is a script, run with the shell's configuration off: `zsh -f`, `fish --no-config`,
`nu -n`, `xonsh --no-rc` and `pwsh -NoProfile -NonInteractive -File`. Startup runs `-c ''`
(PowerShell: `-Command exit`). `true` is called by its full path, since most shells also have it
as a builtin. `taskset` keeps every run on the fast threads, which `lscpu -e=CPU,MAXMHZ` lists. Run
it outside `nix develop` and `nix shell`: they turn off address randomization, and commands then start
about 20% faster than they do for you.

```bash
taskset -c 0-3,12-15 hyperfine -N --warmup 2 --runs 15 'prsh loop.prsh' 'bash loop.bash' 'zsh -f loop.zsh' # ...
```

Loop:

```text
# prsh, xonsh and Python
s = 0
for i in range(100000):
    s = (s + i * i) % 1000003
print(s)
# bash and zsh
s=0; for ((i = 0; i < 100000; i++)); do s=$(( (s + i * i) % 1000003 )); done; echo $s
# dash
s=0; i=0; while [ $i -lt 100000 ]; do s=$(( (s + i * i) % 1000003 )); i=$((i + 1)); done; echo $s
# fish
set s 0; for i in (seq 0 99999); set s (math "($s + $i * $i) % 1000003"); end; echo $s
# nushell
mut s = 0; for i in 0..<100000 { $s = ($s + $i * $i) mod 1000003 }; print $s
# PowerShell
[long]$s = 0; for ([long]$i = 0; $i -lt 100000; $i++) { $s = ($s + $i * $i) % 1000003 }; $s
```

1,000 commands:

```text
# prsh
for i in range(1000):
    $(/usr/bin/true)
# xonsh
for i in range(1000):
    /usr/bin/true
# Python
import subprocess
for i in range(1000):
    subprocess.run(["/usr/bin/true"])
# bash and zsh
for ((i = 0; i < 1000; i++)); do /usr/bin/true; done
# dash
i=0; while [ $i -lt 1000 ]; do /usr/bin/true; i=$((i + 1)); done
# fish
for i in (seq 1000); /usr/bin/true; end
# nushell
for i in 1..1000 { ^/usr/bin/true }
# PowerShell
for ($i = 0; $i -lt 1000; $i++) { & /usr/bin/true }
```

Output:

```text
# prsh and xonsh
print(sum(map(int, $(seq 200000).splitlines())))
# Python
import subprocess
print(sum(map(int, subprocess.run(["seq", "200000"], capture_output=True, text=True).stdout.splitlines())))
# bash and zsh
s=0; while read -r n; do s=$((s + n)); done < <(seq 200000); echo $s
# dash
seq 200000 | { s=0; while read -r n; do s=$((s + n)); done; echo $s; }
# fish
set s 0; for n in (seq 200000); set s (math $s + $n); end; echo $s
# nushell
print (^seq 200000 | lines | into int | math sum)
# PowerShell
(& seq 200000 | Measure-Object -Sum).Sum
```

</details>

## Project status

Version 0.12. See the [changelog](CHANGELOG.md) for what changed.

- [x] The language: `$` commands, `@` values, `${NAME}`, pipes, redirections, globs, background
  jobs, failures as exceptions or as `True` / `False`.
- [x] Scripts, `-c` and stdin, with tracebacks that show your own lines, and `--check` and
  `--translate` for build checks and linters.
- [x] The interactive shell: multi-line blocks, completion, history, Ctrl-R, Alt-., shell mode, job
  control (Ctrl-Z, `fg`, `bg`), terminal integration.
- [x] A Nix package (`nix build`), tested in the Nix sandbox.
- [x] Importing `.prsh` files as modules.
- [x] Syntax highlighting in VS Code.
- [x] Releases: tagged in git and published on crates.io.
- [ ] Daily use as the main interactive shell for a while.
- [ ] A package in nixpkgs.

## Building from source

With Nix (flakes enabled), one command builds prsh and runs all its tests in the Nix sandbox:

```bash
nix build                 # prsh is then ./result/bin/prsh
```

With Cargo, you need Rust and Python as for [installing with Cargo](#cargo), and strace for the
tests. `nix develop` gives a shell with all three. Use this to work on prsh:

```bash
cargo build --release     # prsh is then ./target/release/prsh
cargo test                # unit tests, scripts and real terminal sessions
```

## License

GPL-3.0. The crates used (pyo3, reedline, lscolors, libc and their dependencies) are compatible
with it.
