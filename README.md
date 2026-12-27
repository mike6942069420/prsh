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
files = $*(ls *.rs)                     # a command's output, as a list of lines
for f in files:
    $ rustfmt @f                        # run a command, with a Python variable in it
if "main.rs" in files:
    $ cargo build --release
branch = $(git branch --show-current)   # a command's output, as text
for line in $|(journalctl -f):          # a running command's lines, as they come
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
- **Fast:** it runs commands nearly as fast as the fastest shells, and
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

It needs Rust 1.95 or newer, and Python 3.12 or newer with its development files (`python3-dev`
on Debian and Ubuntu, `python3-devel` on Fedora). prsh runs on that Python, so install the Python
packages you want to use in prsh for it, from your distribution (`python3-requests` on Debian and
Ubuntu) or with pip.

A virtual environment works as with `python3`: prsh sees its packages when its `bin` folder comes
first in `PATH`, as after `source .venv/bin/activate` in bash. It must be made with the version of
Python that prsh runs on. From prsh, which can't run that bash file, write:

```python
${PATH} = $pwd + "/.venv/bin:" + ${PATH}   # for its programs, such as pip
$ prsh                                     # a new prsh, for its packages
```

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

The exceptions are a [virtual environment](#cargo), what `pip install --user` put in `~/.local`, and
`PYTHONPATH`. A `nix-shell` or `nix develop` with Python packages sets `PYTHONPATH`, so prsh started
there sees those packages too. That's handy in a project's dev shell, but it lasts only as long as
that shell.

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
- **`--norc`:** leave out `~/.prshrc`, the history file, the completion files, and what Python loads
  from `~/.local` and `PYTHONPATH`. It helps when one of them is broken.
- **`--check FILE...`:** check the scripts for syntax errors without running them.
- **`--translate FILE...`:** print the Python code the scripts are translated to.
- **`-h`, `--help`:** show the usage.
- **`-V`, `--version`:** show the version.

Options come before the rest, apart or together: `prsh -xi script.prsh`, `prsh -xc 'code'`.

### Exit status

A script exits with the status given to `exit()`, or 0 when it ends. An uncaught `ShellError`
exits with the failed command's status (127 for a program that isn't found, 126 for one that can't
start), and any other uncaught exception (a syntax error included) with 1. Ctrl-C ends a script as
if it were killed by SIGINT, so a calling loop stops too. A wrong option or a missing script exits
with 2, and `--check` with 1 if any script has an error.

### Logs

When a script's output goes to a file or a pipe, `print` holds its lines back, as in `python3`. They
are written before the next command, when there are many, or at the end. With `PYTHONUNBUFFERED=1`
in the script's environment, each line is written at once.

A script can send all its output to a file itself, as with bash's `exec >> out.log 2>&1`.
`sys.stdout = log` isn't enough: it moves what Python prints, but not the output of the commands.

```python
import os
log = open("out.log", "a")
os.dup2(log.fileno(), 1)  # stdout
os.dup2(1, 2)             # stderr
```

### Linting

`--check` finds syntax errors only. For undefined names and typos, run a Python linter on the
translated code, telling it about prsh's own names. Line numbers are yours, columns are the
translated code's:

```bash
prsh --translate s.prsh |
  PYFLAKES_BUILTINS=__prsh_sh__,__prsh_env__,ShellError,prsh_complete pyflakes
```

### Modules

`import name` also finds `name.prsh`, next to the script or anywhere on `sys.path`, so helpers that
use `$` can be shared. A `name.py` in the same folder wins, and so does any module of Python's own
library: a script named `copy.prsh` is never taken for Python's `copy`. `.prsh` modules are translated
on each import, never cached in `__pycache__`.

A script's own folder comes first on `sys.path`, as in Python. Without a script file (the prompt,
`-c`, stdin), the current folder comes last, so a `random.py` that happens to be there never replaces
Python's.

Since Python 3.14, `multiprocessing` and `ProcessPoolExecutor` start processes that read the script
again, as plain Python. In a `.prsh` script, call `multiprocessing.set_start_method("fork")` first.

## The language

A command starts with a `$`. A sign after the `$` says what Python gets from the command:

| Syntax | What Python gets |
|---|---|
| `$(cmd)` | its output, as text. Alone on its line, the output goes to the terminal |
| `$*(cmd)` | its output, as a list of lines, the same as `$(cmd).splitlines()` |
| `$?(cmd)` | whether it succeeded: `True` or `False`. The output goes to the terminal |
| `$!(cmd)` | its output, its errors and its exit code, also when it fails: `.out`, `.err`, `.code` |
| `$\|(cmd)` | its output's lines, one by one, while it runs |
| `$&(cmd)` | its job, which runs in the background |

The command itself is written in one of three ways, the same after each sign:

| Syntax | The command |
|---|---|
| `$(ls -l)` | in brackets, over several lines if needed. Python may follow, as in `$(ls -l).upper()` |
| `$ ls -l` | after a space, up to the end of the line |
| `$ls` | a name alone, which ends where a Python name ends, as in `$ls.upper()` |

A program whose name isn't a Python name needs one of the first two: `$(apt-get)`, `$ ./run.sh`.

The rest is for values:

| Syntax | Meaning |
|---|---|
| `@name`, `@(expr)` | in a command: a Python value |
| `${NAME}` | an environment variable: read it, set it with `${NAME} = value`, delete it with `${NAME} = None` |
| `${0}`, `${1}`... | the script's name and arguments |

A variable that isn't set and an argument that isn't given are `None`, so `${EDITOR} or "vi"` is
bash's `${EDITOR:-vi}`.

### Example

```python
#!/usr/bin/env prsh
# backup.prsh REPO: archives REPO's Python files in ~/backups, then pushes REPO.
import sys

repo = ${1}                                   # the script's first argument
${TZ} = "UTC"                                 # set for the commands that follow
day = $(date +%F)                             # a command's output, as text
archive = ${HOME} + f"/backups/{day}.tgz"     # read an environment variable
files = $*(git -C @repo ls-files '*.py')      # its lines, in a list
$ mkdir -p ~/backups                          # ~ is the home directory
$ tar czf @archive -C @repo @files            # @name: one argument; a list: one each
$ tar tzf @archive | wc -l                    # a pipeline, output on the terminal
if not $?(git -C @repo diff --quiet):         # True or False, in place of an error
    print(repo, "has changes to commit")
push = $!(git -C @repo push)                  # everything about it, in place of an error
if not push:
    print(f"push failed with status {push.code}: {push.err}", file=sys.stderr)
print(f"done by {$whoami}")                   # a command without arguments, in an f-string
```

### Rules

1. **Output.** A command alone on its line writes to the terminal, so `$ htop` and `$ vim f` work.
   Anywhere else, its value is used. `x = $(ls)` is its stdout as a `str`, without the newlines at
   its end. Its stderr goes to the terminal all the same. The value comes when the command ends. To
   read the lines of one that keeps running (`swaymsg -t subscribe`) as they come, use `$|`, as in
   **Lines as they come** below.
2. **Failure is an exception.** A command that exits with a non-zero status raises `ShellError`,
   which has `.code`, `.cmd` and `.out` (the captured output, if any). A script stops at the first
   failure, and an interactive line stops where it failed. Two signs give the failure as a value
   instead:
   - `$?` gives `True` or `False`, not bash's 0 for a success: `if $?(grep -q x f):`, or
     `$?(rm stale.lock)` when a failure doesn't matter.
   - `$!` gives the output, the errors and the exit code, and counts as true if the command
     succeeded: `r = $!(git push)`, then `if not r: print(r.err)`. Nothing shows while it runs, not
     even a question or a progress bar that goes to stderr.

   A command that can't start (not found, a redirection's missing file) still raises, and so does
   Ctrl-C. Pipelines fail if any command fails. A command killed because its reader stopped reading
   isn't a failure: `yes | head`, or `prsh s.prsh | head`. Tracebacks show the lines you wrote. Those
   of prsh code come without Python's `^^^` column markers.
3. **No word splitting.** An inserted value is always exactly one argument, even if it contains
   spaces. The only exception is what a `for` can loop over, other than text: a list, a set, a
   generator... It gives one argument per element: `$ rm @files`,
   `$ rm @(f for f in files if f != "a")`. `None` is an error. `bytes` are passed as they are.
   Other values are converted with `str()`. `${NAME} = value` converts it the same way.
4. **Python decides when.** Each `$...` is rewritten into a function call, and Python runs it when
   it reaches it, with the current values of `@...`: `for i in range(3): $ echo @i`. It can be
   anywhere in Python code, also in an f-string's `{}`, where a command with arguments needs its
   brackets: `f"{$(date +%F)}.tgz"`.

### Inside a command

- **Words:** separated by spaces. A command ends with its line, or in brackets with the `)`, where
  newlines count as spaces. A `\` or a `|` at the end of a line goes on with the next one.
- **Values:** `@name`, `@(expr)`, `${NAME}`, and a command's output (`$name` or `$(...)`) work
  anywhere in a word, also in `"..."`: `mv @f @f.bak`, `--prefix=${HOME}/x`, `"by @name"`. A name
  ends where a Python name ends, so an attribute needs brackets: `@(r.out)`. A list must be a word
  of its own. The signs are only for Python code, so a command's lines, one argument each, are
  `@($*(git ls-files))`.
- **Addresses:** in `me@host` and `${USER}@host`, the `@` is text, as it comes right after a letter,
  a digit, `_`, `)` or `}` (`me@@host` gives the value of `host`). So is a `$` or a `@` that no name
  or bracket follows: `git diff @`.
- **Special characters:** `~` (the home directory) and `#` (a comment) are special only at the
  start of a word, so `nix build .#pkg` stays literal.
- **Quotes:** `'...'` is fully literal: `curl -d '@data.json'`. `"..."` is too, except for the
  values above and a `\` before `"`, `\`, `$`, `@` or `` ` ``. Outside quotes, `\` escapes any
  character.
- **Globs:** `*`, `?`, `[abc]` and `**` (any number of folders, but not hidden ones or links to
  folders). `dir/**` gives `dir/` itself and the files too. `*` doesn't match dotfiles, `.*` does.
  Names are sorted with capitals first (`B a c`), where bash follows your language. A pattern that
  matches nothing is an error. When there may be no such file, use Python's own:
  `$ rm -f @(glob.glob("*.o"))`. A `[` that nothing closes is plain text: `$?([ -f x ])`.
- **Pipes and redirections:** `|`, `>`, `>>`, `<`, `2>`, `2>>`, `2>&1`, and `<<< @text` (a Python
  string as stdin, with a newline added unless it ends with one). `1>` is `>`. `2>&1` sends stderr
  wherever stdout goes, whatever the order.
- **Not supported, on purpose:** `;`, `&&` and `||` (write one command per line, as a failure
  already stops the rest, and test one with `if not $?(...)`), heredocs, brace expansion,
  `FOO=1 cmd` (use `$ env FOO=1 cmd`), `` `cmd` `` (use `$(cmd)`), `$'\t'` (use `@('\t')`) and
  `<(cmd)` (write to a file first).

### Commands that keep running

- **Jobs:** `$&` runs the command in the background, with its output on the terminal, and gives its
  job: `job = $&(server)`. Its stdin is empty unless you redirect it. `job.pid` is its process ID (a
  pipeline's last command's, as bash's `$!`), and `job.running` tells whether it still runs.
  `job.wait()` waits for it, and raises `ShellError` if it failed, as any command does. `job.kill()`
  ends it, with what it started, unless it has already ended. To run several at once:
  `jobs = [$&(gzip @f) for f in files]`, then `job.wait()` for each. At the prompt, a job shows its
  number for `fg`, `[1] 4242`, and a later prompt says how it ended. In a script, a job runs without a
  terminal, so one that asks for a password there fails at once.
- **When prsh ends:** all that it still runs ends too: its jobs, the command that a script waits
  for, what Python started (`subprocess`, `multiprocessing`), and what these started. That is so
  when the script is over, when you leave the shell or close its window, and when a signal or a
  crash ends prsh. Each gets SIGTERM, then SIGKILL if it still runs 10 seconds later. So a script
  must wait for its jobs (`job.wait()`), or they are cut off, and prsh says how many were. To keep a
  program running, start it with `setsid -f`: `$ setsid -f server`. `nohup` isn't enough, nor is
  Python's `webbrowser.open(page)` on a script's last line: write `$ setsid -f xdg-open @page`. A
  program that puts itself in the background stays too (`tmux`, `wl-copy`). `kill -9` leaves prsh no
  time for this: its jobs still get SIGTERM, but nothing else does. On a server, run the script as a
  systemd service: systemd then ends the rest. In a container, use `docker run --init`, as for
  Python. Otherwise, processes that have ended and that nothing waits for stay as zombies.
- **Lines as they come:** `$|` gives the output to Python line by line:
  `for line in $|(swaymsg -t subscribe '["output"]'):`. The command starts at once. Each line is a
  `str` without its `\n` or `\r\n` (a lone `\r` doesn't end a line), blank lines included. Its stdin
  is empty unless you redirect it. If it fails, `ShellError` comes after its last line. Leaving the
  loop early (`break`, an exception, Ctrl-C), or dropping the value, ends the command with SIGTERM,
  and prsh waits for it to end. At the prompt it runs without a terminal, in a session of its own. A
  program that would ask something there, as `sudo` does for a password, fails at once instead of
  waiting (run `sudo -v` first). Ctrl-C reaches prsh, which ends the command with what it started,
  and it never shows in `jobs`. Many programs hold back their output when it goes to a pipe rather
  than a terminal, so lines may come late or in bunches. `stdbuf -oL cmd` fixes that for most, or the
  program's own option: `grep --line-buffered`, `python3 -u`. Alone on its line, where nothing reads
  its lines, `$|(cmd)` is the same as `$(cmd)`.

### Builtins

They run inside prsh, so they can't be used in a pipeline, be redirected, or with `$|` or `$&`.

- **`cd`:** `cd` alone goes home, `cd -` goes to the previous directory. After `cd link`, `cd ..`
  goes to the parent of the link's target, unlike bash. It updates `PWD`, which prsh also sets as it
  starts, and `OLDPWD`.
- **`jobs`, `fg`, `bg`:** in the interactive shell, Ctrl-Z suspends the running command, and the rest
  of what you typed doesn't run, as after Ctrl-C. `$ jobs` lists the jobs, with the number, the
  process ID and the state of each: `[2] 4242 stopped  vim f`. `$ fg` resumes the last one in the
  foreground, `$ fg 2` or `$ fg %2` that one, and `$ bg` does the same in the background. Ctrl-Z does
  nothing to a command whose output Python gets, as in `x = $(cmd)`, nor to one that another thread
  or a forked process runs. The stdin of the latter is empty.
- **`exit`:** ends the shell, or the script, as Python's `exit()` does. `$ exit 3` ends it with
  status 3.
- **Bash's others:** Python does their work. `export A=1` is `${A} = "1"`, `read x` is `x = input()`
  (which also takes the rest of a file or a pipe from the commands after it), `wait` is `job.wait()`,
  `source lib.sh` is `from lib import *`, and `alias` is a function in `~/.prshrc`.

At the prompt, Ctrl-D on a line with nothing typed leaves too. If there are jobs left, the first
Ctrl-D only says so, and a second one ends them and leaves. Ctrl-C stops the running command or
Python code, without a traceback: the prompt comes back, and a script ends as if killed by Ctrl-C.
To clean up first, catch `KeyboardInterrupt`. Two things differ from bash. A script ends even when
its command uses Ctrl-C for something else (`less +F`). And if the script has a handler of its own
(`signal.signal`), it runs, but the script still ends when Ctrl-C ended the command. A script that
ignores Ctrl-C (`signal.SIG_IGN`) goes on, and so do its commands.

A handler for any other signal runs once the command has ended, as bash's `trap` does, but at once in
`job.wait()` and in a `$|` loop. So `signal.alarm` doesn't stop a command that takes too long. Use
`$ timeout 10 cmd`. Without a handler, SIGTERM (`kill`, `timeout`, `systemctl stop`) and SIGHUP end a
script without its `finally:` and `with` blocks, as in `python3`. For SIGTERM,
`signal.signal(signal.SIGTERM, lambda *_: exit(143))` has them run.

## Interactive shell

The prompt takes exactly what a script takes. prsh only types the first `$ ` of each new line for
you, since most lines are commands:

```text
[me@laptop:src] $ ls
main.rs  run.rs
[me@laptop:src] $ wc -l main.rs
414 main.rs
[me@laptop:src] files = $*ls
[me@laptop:src] len(files)
2
```

That `$ ` is text like any other. To write Python, delete it, with two Backspaces or Ctrl-U. To go
back to a command, type `$ ` again. A command pasted after it can have a `$ ` or a sign of its own.
With nothing after it, or only a comment, it runs nothing.

### Editing

- **Enter:** runs what you typed, wherever the cursor is, as soon as it's complete, even a one-line
  block like `for f in $*ls: print(f)`. It adds a line instead, after the cursor's and indented
  automatically, when the input isn't finished: an open bracket or quote, a line ending with `:` or
  `\`, a command ending with `|`, or an indented line inside a block. There, Ctrl-U takes the
  indentation away, for an `else:`. An empty line runs the block, typed or recalled from history.
  Pasted text is inserted as it is, and runs on Enter. As in Python's prompt, each line that is an
  expression shows its value, in a paste too: `2 + 2` shows `4`, and `$&(cmd)` its job, `[1] 4242`.
- **Up, Down:** go through every line of the history, whatever you typed and wherever the cursor is,
  as in bash. In a block, they go through its lines first. A line you change on the way stays changed
  until you press Enter, and what you were typing comes back after the newest line. Ctrl-P and Ctrl-N
  do the same. Page Up goes to the oldest line, and Page Down back to what you were typing.
- **Ctrl-R:** searches the history for the text you type. Ctrl-R again goes to older matches, and
  Ctrl-G or Esc cancels. Enter puts the match on the line (Enter again runs it, unlike bash). Any
  other key does so too, then does its work: Up goes on from that line, and Home goes to its start.
- **Ctrl-A, Home:** go to the start of the line, after its `$ `. Pressed again, before it.
- **Alt-.:** puts the last word of the last command at the cursor, as written, quotes included. So
  after `$ mkdir new-folder`, typing `cd ` and Alt-. gives `$ cd new-folder`. Pressed again, it puts
  the last word of the command before in its place. Lines without a command are skipped.
- **Other keys:** the usual emacs-style ones: Ctrl-E, End, Ctrl-Left/Right or Alt-B/F, Ctrl-W/U/K/Y,
  Alt-Backspace, Ctrl-D, Ctrl-L, and Ctrl-Z to undo.

### Completion

Tab completes commands, files (dotfiles included) and Python names, also after `@` (a bare `@`
lists your own names) and in `@(...)` in a command. It completes only folders and programs for a
command typed as a path (`./ru`), only folders after `cd`, job numbers after `fg` and `bg`, and
its options after `prsh`. As in bash, a word of a command (`@name` included) gets a space after it
once completed, unless it ends with `/` (a folder), `=` or `:` (`host:` for scp). Python names
elsewhere get nothing, nor does a command written `$name`, which Python may follow.
With several choices, Tab completes what they share and lists them, sorted, with files colored as
`ls` does (from `LS_COLORS`). The arrow keys move through the list, and Enter takes one. Typing more
of the word shortens the list. A space, or any sign but `_`, `-` and `.`, closes it, as Esc does.
Ctrl-G closes it and gives back the line as it was before Tab.

### Completion files

A completion file teaches Tab a program's own words: `git.prsh` completes what follows `git`.

```python
# ~/.config/prsh/completions/git.prsh
def complete(words):
    if len(words) == 2:
        return ["add", "checkout", "commit", "push", "status"]
    if words[1] == "checkout":
        return $*(git branch --format='%(refname:short)')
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
  command or a loop that takes too long), and nothing is listed. Reload the shell to see a change to
  a file.
- **Other commands:** `prsh_complete(words)` completes `words` as a command line of its own, as Tab
  would, so a command that runs another takes its completion: `sudo.prsh` is
  `def complete(words): return prsh_complete(words[1:])`.
- **Errors:** an error in the file shows its traceback once, above the line, and Tab completes
  files instead. Commands run there get no terminal: they read nothing, what they print isn't shown
  (a failure still raises `ShellError`), and `-x` leaves them out.

`--norc` loads none. The [`examples/completions`](examples/completions) folder has files for about
830 programs, from ls, find and scp to apt, pip, tmux and terraform. Many share one file, linked
under their names as in bash-completion: `ls.prsh` reads the options of most programs from their
`--help`, and `docker.prsh` asks any program written with Go's cobra library (`ansible.prsh`,
`flask.prsh` and `sops.prsh` do the same for argcomplete, click and urfave/cli).

### Configuration

- **`~/.prshrc`:** run by interactive shells only, in the prompt's namespace. Put your imports and
  helper functions there. `~` is `HOME`, or without it the home folder that the system has for you.
  With a relative `HOME`, there is no `~/.prshrc`, and the history is kept in memory only.
- **History:** the last 10,000 entries, saved to `~/.prsh_history` after each command, one per line
  (newlines inside a block are written `<\n>`). The file is created readable only by you. When it
  can't be read or written, or `~/.prshrc` can't be read, the shell says so and starts anyway.
- **Prompt:** `[user@host:dir]`, unless `sys.ps1` is set, as in Python. Its `str()` is taken
  before each prompt, so an object whose `__str__` computes it can show anything. Colors are
  escape sequences in the text. Those that move the cursor leave a gap before what you type.
  `sys.ps2` goes before continuation lines. If `str()` fails, its traceback is printed and the
  default is used:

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
   files = __prsh_sh__("*", "ls *.rs")
   for f in files:
       __prsh_sh__("", "rustfmt @f", f)
   __prsh_env__["EDITOR"] = "vim"
   ```

2. **Python** runs that code, so loops, conditions and the value of `@f` are plain Python.
3. **Rust** does the shell's work when Python reaches a command. It expands globs and `~`, opens
   redirections, connects pipes, starts the programs, waits for them, and turns a failure into
   `ShellError`.

That's why any Python program runs unchanged, and why tracebacks show your own line numbers. And
prsh is as fast as Python, because no extra interpreter sits in between.

## Performance

prsh starts like Python, runs commands nearly as fast as the fastest shells, and runs script logic
at Python's speed: several times faster than bash and zsh.

| Shell | Startup | 1,000 commands | Loop | Output | Memory |
|---|--:|--:|--:|--:|--:|
| **prsh 0.15** | **9.4 ms** | **301 ms** | **19 ms** | **24 ms** | **13 MiB** |
| dash 0.5.13 | 0.4 ms | 286 ms | 80 ms | 83 ms | 2.7 MiB |
| bash 5.3 | 1.1 ms | 361 ms | 137 ms | 464 ms | 4.1 MiB |
| zsh 5.9 | 1.6 ms | 387 ms | 56 ms | 360 ms | 4.4 MiB |
| fish 4.9 | 1.0 ms | 294 ms | 1,255 ms | 2,508 ms | 8.3 MiB |
| nushell 0.117 | 6.4 ms | 423 ms | 74 ms | 49 ms | 32 MiB |
| xonsh 0.25 | 112 ms | 6,885 ms | 120 ms | 150 ms | 45 MiB |
| PowerShell 7.7 | 61 ms | 484 ms | 199 ms | 850 ms | 88 MiB |
| Python 3.14 (reference) | 8.9 ms | 313 ms | 18 ms | 29 ms | 12 MiB |

- **Startup:** running an empty command, from launch to exit.
- **1,000 commands:** running the `true` program 1,000 times.
- **Loop:** 100,000 rounds of integer arithmetic.
- **Output:** adding up the 200,000 lines that `seq 200000` prints, in the shell's own language.
- **Memory:** the most memory the shell uses to start.

Each time is a whole run, startup included, and the mean of 5 to 40 runs with
[hyperfine](https://github.com/sharkdp/hyperfine) 2.0. They were measured on an AMD Ryzen AI 9 HX
370 laptop on AC power, under NixOS, with nixpkgs' version of each shell, on 2026-12-27. Each run
was pinned to the processor's 8 fast threads. Its other 16 are slower Zen 5c cores, which made the
times vary from run to run. Python isn't a shell: it is the same work in plain `python3`, with
`subprocess` for the commands.

The environment had 111 variables, as in any program of that desktop session. That matters for
xonsh: with only 5, its 1,000 commands took 0.8 s instead of 6.9 s. Those of the others took 2 to
18% less.

Startup is where prsh loses: about 8 ms more than bash, which is Python starting. You won't
notice it at a prompt, but a prsh script that another program runs thousands of times will.

Nearly all of the time is Python's and the kernel's, so every release measures about the same. Since
0.11, a script takes about 0.9 ms more at its end: it ends as Python does, which saves the files left
open and waits for the threads. Since 0.15, it starts 0.25 ms faster.

<details>
<summary>Every version</summary>

Each built from its tag with `nix build`, with the same Python 3.14, and measured on 2026-12-27 as
above.

| Version | Startup | 1,000 commands | Loop | Output | Memory |
|---|--:|--:|--:|--:|--:|
| 0.15.0 | 9.8 ms | 300 ms | 18.4 ms | 24.0 ms | 13.4 MiB |
| 0.14.0 | 9.8 ms | 302 ms | 18.9 ms | 24.0 ms | 13.4 MiB |
| 0.13.0 | 9.8 ms | 299 ms | 18.7 ms | 24.0 ms | 13.4 MiB |
| 0.12.0 | 9.9 ms | 300 ms | 18.8 ms | 23.9 ms | 13.3 MiB |
| 0.11.0 | 9.7 ms | 301 ms | 18.6 ms | 24.0 ms | 13.3 MiB |
| 0.10.0 | 9.1 ms | 301 ms | 18.3 ms | 22.9 ms | 13.4 MiB |
| 0.9.0 | 9.2 ms | 301 ms | 18.3 ms | 22.9 ms | 13.5 MiB |
| 0.8.0 | 9.0 ms | 300 ms | 18.1 ms | 22.8 ms | 13.3 MiB |
| 0.7.1 | 9.1 ms | 302 ms | 18.0 ms | 22.8 ms | 13.3 MiB |
| 0.7.0 | 9.1 ms | 301 ms | 18.2 ms | 22.7 ms | 13.4 MiB |
| 0.6.0 | 9.1 ms | 301 ms | 18.3 ms | 23.2 ms | 13.3 MiB |
| 0.5.0 | 9.1 ms | 301 ms | 18.3 ms | 22.9 ms | 13.5 MiB |
| 0.4.1 | 9.1 ms | 300 ms | 18.0 ms | 23.1 ms | 13.4 MiB |
| 0.4.0 | 9.1 ms | 300 ms | 18.1 ms | 22.8 ms | 13.4 MiB |
| 0.3.0 | 9.2 ms | 301 ms | 18.5 ms | 23.1 ms | 13.3 MiB |
| 0.2.1 | 8.9 ms | 298 ms | 18.0 ms | 23.0 ms | 13.3 MiB |
| 0.2.0 | 8.9 ms | 298 ms | 18.1 ms | 23.5 ms | 13.3 MiB |
| 0.1.0 | 8.9 ms | 299 ms | 17.9 ms | 22.8 ms | 13.3 MiB |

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

Version 0.15. See the [changelog](CHANGELOG.md) for what changed.

- [x] The language: `$` commands and the signs that say what Python gets, `@` values, `${NAME}`,
  pipes, redirections, globs, failures as exceptions or as values.
- [x] Scripts, `-c` and stdin, with tracebacks that show your own lines, and `--check` and
  `--translate` for build checks and linters.
- [x] The interactive shell: multi-line blocks, completion, history, Ctrl-R, Alt-., job control
  (Ctrl-Z, `fg`, `bg`), terminal integration.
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

With Cargo, you need Rust and Python as for [installing with Cargo](#cargo), and strace, bash and
setsid (of util-linux) for the tests. `nix develop` gives a shell with these. Use this to work on
prsh:

```bash
cargo build --release     # prsh is then ./target/release/prsh
cargo test                # unit tests, scripts and real terminal sessions
```

## License

GPL-3.0. The crates used (pyo3, reedline, lscolors, libc, unicode-ident and their dependencies) are
compatible with it.
