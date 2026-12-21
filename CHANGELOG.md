# Changelog

Changes you can notice when using prsh, newest first. **Breaking** marks a change that can make an
existing script behave differently.

## 0.10.0 (2026-12-21)
- Alt-. puts the last word of the last command at the cursor, as in bash. Pressed again, it takes
  the one of the command before.

## 0.9.0 (2026-12-21)
- `$(cmd |)` gives a command's output line by line, as it comes, as in
  `for line in $(journalctl -f |):`. Leaving the loop early ends the command. A trailing `|` was a
  syntax error.
- `examples/sway-outputs.prsh` runs a command each time a monitor is plugged in or out, from
  sway's events as they come. `follow-log.prsh` notifies new journal lines that match, and
  `basics.prsh` and `git-authors.prsh` use `$(cmd |)` too.
- At the prompt, `job.kill()` also ends what the job's commands started, as Ctrl-C does for a
  command.
- `examples/tutor.prsh`, a tutorial in the interactive shell (`prsh -i examples/tutor.prsh`): a
  lesson for each rule, each with a task that it checks before showing the next.

## 0.8.0 (2026-12-21)
- Ctrl-X during a Ctrl-R search leaves the search, as Esc does, and switches the line typed before
  it. It did nothing.
- Ctrl-G closes the completion list and gives back the line as it was before Tab.
- About 580 more example completion files, for the programs bash-completion covers that are still
  in use: lvm, cryptsetup, ps, dpkg, rpm, tcpdump, xrandr, sysctl..., and, by asking the program,
  any Python program written with argcomplete or click and any Go program written with
  urfave/cli. `ping.prsh` (and dig, nmap...) completes options too, and `python.prsh` modules
  for pydoc.
- `$?(...)` and `$?word` run a command and give `True` if it succeeded, `False` if not, instead of
  raising `ShellError`: `if $?(grep -q x f):`, or `$?(rm stale.lock)` when a failure doesn't matter.
  Inside a command, `$?` is a syntax error.
- `$(cmd &)` gives the job, also as a value: `job = $(server &)`. It has `job.pid`, `job.running`,
  `job.wait()`, which raises `ShellError` if the job failed, and `job.kill()`.
- At the prompt, a paste of several lines shows the value of each expression line, as typing them
  one by one does: `[1] 4242` for each `$(cmd &)`.
- `$(cd dir &)` raises `ShellError`, as do `jobs`, `fg` and `bg` with `&`. It changed the
  directory at once.
- A pipeline stopped by Ctrl-Z after one of its commands failed still fails once `fg` resumes it,
  and the error names the command that failed. The failure was forgotten.
- A job that `fg` resumes and Ctrl-Z stops again keeps its number.

## 0.7.1 (2026-12-21)
- The Nix package no longer fails to build now and then on a busy machine: the tests typed keys
  before the shell was ready for them.
- Tab adds no space after a word ending with `:`, so `scp host:` goes on with the host's files.
- `examples/completions`: about 230 more programs, from ls, find, scp, ip and mount to apt,
  pacman, pip, rustup, tmux, gpg, terraform and aws. Programs that share a file are linked to it:
  `ls.prsh` reads the options and commands of most programs from their `--help`.

## 0.7.0 (2026-12-20)
- `-x` prints each command to stderr before it runs, expanded and quoted.
- `-i` starts the interactive shell after a script or `-c`, in its namespace, without
  `~/.prshrc`.
- Completion files: `<command>.prsh`, in `~/.config/prsh/completions/` or `prsh/completions/` in
  `$XDG_DATA_DIRS`, defines `complete(words)`, which Tab calls for that command's arguments.
  `--no-completions` loads none.
- `examples/`: scripts, and completion files for git, docker, nix, cargo, ssh, systemctl, sudo
  and more.
- Tab completes folders after `cd`, job numbers after `fg` and `bg`, and prsh's options after
  `prsh`, and only folders and programs for a command typed as a path (`./ru`). A word ending
  with `=` isn't followed by a space.
- Tab completes `@name` in a command with Python names, and a bare `@` lists the session's own.
- The Nix package installs a man page, `man prsh`, made from the README.
- Ctrl-C stops a completion file that takes too long, and Esc then closes its empty list.
- Without `HOME`, or with a relative one, the interactive shell runs no `.prshrc` and keeps its
  history in memory. It used the current folder's files.
- `exit()` in `~/.prshrc` runs `atexit` functions and writes out what was printed.
- A script's background commands no longer stay as zombies once they end.
- A failed command longer than 117 bytes with non-ASCII text no longer crashes prsh.
- The `^` under a syntax error is in the right column after non-ASCII text.
- `prsh --translate script.prsh | head` no longer crashes.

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
  so `"me@example.com"` stays as written. Write `"@(name)"` to insert a variable.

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
  terminal. Otherwise `prsh` runs the script on stdin (`$(prsh)` no longer hangs).
- Fixed: `$` commands in a lambda (`f = lambda: $ls`) are captured, not run as statements.
- NixOS: an overlay (`pkgs.prsh`, built with the system's nixpkgs) and `withPackages` to add
  Python packages.
- VS Code extension for `.prsh` files (`nix build .#vscode`).

## 0.1.0 (2026-12-13)
The first version.
- The language: `$` commands, `@` values, `${NAME}`, pipes, redirections, globs, background
  commands, failures as `ShellError` exceptions.
- Scripts, `-c` and stdin, with tracebacks on your own lines, and `--check` and `--translate`.
- Importing `.prsh` files as modules.
- The interactive shell: multi-line blocks, completion, history (readable only by you), Ctrl-R,
  Ctrl-Space and Ctrl-X, job control, terminal integration.
- A Nix package, tested in the Nix sandbox.
