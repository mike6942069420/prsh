# Changelog

Changes you can notice when using prsh, newest first. **Breaking** marks a change that can make an
existing script behave differently.

## 0.15.0 (2026-12-27)
- **Breaking:** a `.prsh` file never takes the place of a module of Python's own library. A script
  named `copy.prsh` ran when another one in its folder imported `logging`, which imports Python's
  `copy`. If a module of yours has the name of one of Python's (`secrets.prsh`), rename it.
- **Breaking:** at the prompt, Ctrl-Z stops `$?(cmd)`, as it stops a command alone on its line. It did
  nothing. It still does nothing to a command whose output Python gets, as in `x = $(cmd)`.
- **Breaking:** `<<< @text` adds no newline to a text that ends with one. It always added one, so
  `$ tee notes.txt <<< @text` wrote an empty line at the end of such a text.
- **Breaking:** `--norc` takes the place of `--no-completions`. It leaves out the completion files,
  and also `~/.prshrc`, the history file, and what Python loads from `~/.local` and `PYTHONPATH`.
- At the prompt, tracebacks show the lines you typed. They only gave their numbers.
- In `prsh s.prsh > log 2>&1`, what a script printed comes before the error that ends it. It came
  after.
- One Ctrl-C stops `x = $(cmd)` also when the command left a process behind that holds its output. It
  took two.
- `examples/completions/git.prsh` gives files where git takes them (`git diff src/m`,
  `git checkout -- a`), and shows names such as `é.txt` as they are. If you copied this file, copy it
  again.
- Tab after `setsid -f` completes the program to start, with `examples/completions/setsid.prsh`.
- Enter after a command that ends with `:` (`$ echo to @host:`) keeps the indentation. It added more,
  and the block was then a syntax error. On an empty line in open brackets, Enter adds a line.
- Tab after `repo.branch.` runs your code when `branch` is a property. Ctrl-C now stops one that takes
  too long, and what its commands print no longer goes over the line.
- Clearer errors for `$ echo $user` (a variable is `@user` or `${user}`), `$ echo @x[0]` (write
  `@(x[0])`), `$ echo @len(x)` and `$ grep = f` (quote the `=`).
- `fg` in a thread is an error. It ended the shell.
- `job.kill()` never ends what a command that has already ended left behind. Sometimes it did.
- pytest loads plugins and fixtures written as `.prsh` modules. It read them as Python.
- Tracebacks show Python's `^^^` marks for the lines of `.py` modules, and python3 no longer loses
  them for a module that prsh imported first.
- With the Nix package, a script that starts itself again with `sys.orig_argv` keeps its Python
  packages.
- Building with Python 3.11 stops with an error that says why. It gave a prsh that refused commands in
  f-strings.
- prsh starts 0.25 ms faster.

## 0.14.0 (2026-12-27)
- **Breaking:** prsh needs Python 3.12 or newer. It was 3.11.
- An f-string's `{}` takes commands and `${NAME}`, as any other Python code does:
  `print(f"{$whoami} on {$(uname -n)}")`. It was a syntax error.
- In bash, `prsh s.prsh > >(sort > log)` writes the log. Since 0.13, prsh ended `sort` as it ended
  itself, and the log stayed empty.
- Tab's list closes when you type past the word that it completes, with a space for example. It stayed
  open, and Enter then put one of its files on the line: `cp notes back` could become
  `cp notes backup.txt`.
- `examples/completions/git.prsh` never runs an alias. With one that starts with `!`, such as
  `wip = !git add -A`, Tab after `git wip --` ran it. If you copied this file, copy it again. It also
  gives what a command can do: `git stash ` then Tab lists `pop`, `apply` and so on.
- Ctrl-C ends a script also when its command catches it and then fails, as `pytest` does. The script
  showed a traceback, and a loop around it in bash went on.
- A block from the history runs again: Up, then Enter twice. Enter only added empty lines.
- A script that uses up the memory it may have (`ulimit -v`) ends with an error. It hung.
- What you type has the terminal's own color, and what you select is reversed. Both were white, hard to
  read on a light background.
- `~/.prsh_history`, once deleted, comes back readable only by you. It was readable by everyone.
- Without `HOME`, as in a systemd service, `~` is the home folder that the system has for you, as in
  bash. It was an error, and the shell kept no history. The prompt shows `~` also when `HOME` goes
  through a link.
- Ctrl-Z at the prompt leaves the `$ ` that prsh typed. Without it, the next command was Python.
- Ctrl-A in a block goes after the `$ ` of an indented command, as it does elsewhere.
- Ctrl-Y gives back what Alt-Backspace cut.
- Tab after `cd ..` adds the `/`, and it completes Python names in any alphabet, such as `नमस्ते`.
- Enter after `$(sort names >` waits for the file's name. It ran the line, which was an error.
- What the commands of a completion file print isn't shown. It went over the line being typed.
- A `sys.ps1` that shows the folder works when the folder's name isn't UTF-8.
- `prsh -xc CODE` works, as `prsh -x -c CODE` does. It was an unknown option.
- `PYTHONFAULTHANDLER=1` says where a script crashed, as with python3. Since 0.13, it said nothing.
- A syntax error in a `.prsh` module shows only your lines, without those of Python's own import.
- A script on stdin has a `__file__` (`<stdin>`), and `sys.orig_argv` isn't empty, as with python3.
- In `"..."`, `` \` `` is a backquote, as in bash. It kept its `\`.
- Clearer errors for `$ x = 3` and `$ print("hi")` (remove the `$`), `$ FOO=1 cmd` (write
  `$ env FOO=1 cmd`), `$ cmd >&2` and `$ cmd |& less` (write `2>&1 |`).

## 0.13.0 (2026-12-27)
- **Breaking:** a sign after the `$` says what Python gets, in place of a `&` or a `|` at the end of
  the command. `$(server &)` is now `$&(server)`, and `$(journalctl -f |)` is `$|(journalctl -f)`.
  The old forms are errors that say so, and `prsh --check *.prsh` finds them.
- **Breaking:** at the prompt, each new line starts with `$ `, for a command to follow. It is text
  like any other. To write Python, delete it, with two Backspaces or Ctrl-U. Shell mode and Ctrl-X
  are gone, and the prompt no longer ends with `@`. Lines of the old history still run, and so does
  a command pasted with a `$ ` or a sign of its own.
- **Breaking:** a `$name` ends where a Python name ends. `$wl-paste` is now `$(wl-paste)`, and
  `$./run.sh` is `$ ./run.sh`.
- **Breaking:** in a command, `@name` and `$name` work anywhere in a word and in `"..."`, as the
  forms with brackets do: `$ mv @f @f.bak`, `$ echo "by @name"`. They were text there. An address
  (`me@host`) still is.
- **Breaking:** all that prsh still runs ends with it: when a script is over, when you leave the
  shell or close its window, and when a signal or a crash ends prsh. Each process gets SIGTERM, then
  SIGKILL if it still runs 10 seconds later. Background jobs went on running, and so did what Python
  started with `subprocess`. A script must wait for its jobs (`job.wait()`), or they are cut off,
  and prsh says how many were. To keep a program running, write `$ setsid -f server`. `nohup` isn't
  enough. After `kill -9`, only the jobs end, not what they started.
- **Breaking:** a script's background job runs without a terminal, so `sudo` there fails at once
  rather than ask for a password. Ctrl-C reaches only the script, and `job.kill()` also ends what the
  job started, as at the prompt.
- **Breaking:** bash's `` `cmd` `` and `$'...'`, outside quotes, are errors that say what to write
  instead: `$(cmd)` and `@('...')`. They were plain text.
- After a space, a command is the rest of the line: `$ ls -l`, `day = $ date +%F`. It was an error.
- `$*(cmd)` gives a command's lines in a list, the same as `$(cmd).splitlines()`:
  `for f in $*(git ls-files):`.
- `$!(cmd)` gives a command's output, errors and exit code, also when it fails: `r = $!(git push)`,
  then `if not r: print(r.err)`.
- Up goes through every line of the history, whatever you typed, as in bash. Out of shell mode, it
  found only the lines that start like what you typed. Ctrl-R searches.
- Up and Down go on from the line shown also after you move the cursor or change that line, as in
  bash. Up started again from the newest line, and Down did nothing. A changed line stays changed
  until you press Enter.
- In a Ctrl-R search, any other key takes the line found, then does its work, as in bash: Up shows
  the line before it, and Home goes to its start. Most keys dropped the line, and Up looked for
  another one.
- Ctrl-W cuts back to the last space, so a whole path, as in bash. It cut only the last part, as
  Alt-Backspace still does.
- Tab with nothing to complete leaves the line alone, as in bash. `NO RECORDS FOUND` stayed open and
  took the arrow keys, and a completion file that Ctrl-C stopped ran again at each key.
- The screen no longer breaks when the terminal answers late, as after a connection that stalled for
  2 seconds or a laptop that slept, nor when a program ends without reading that answer. Each later
  prompt was drawn over the output, until you opened a new shell.
- What a background job prints while you type stays on the screen, as in bash. The next key wiped it.
- Over a slow connection (ssh), Enter runs the line at once, and the next prompt shows at once. prsh
  asked the terminal where the cursor is four times for each command. It asks once now, at the first
  key after a pause of a second. Keys that arrive together with Alt-. are no longer lost.
- Ctrl-Z and `$ jobs` show the process ID: `[1] 4242 stopped  vim f`. `$ fg %1` works, as in bash.
- Ctrl-A and Home go to the start of the command, after its `$ `, and pressed again, before it.
- Alt-. also takes the last word of a command inside a line of Python: `x = $(ls foo)`.
- `-x` shows the command of a job or a stream without its `&` or `|`.
- Ctrl-U in a block cuts to the start of the cursor's line, as in bash. It cut the whole block.
- A command whose stdin is a file always gets the terminal in time: `$ less < file` could be stopped
  as it started.
- A script can catch a Ctrl-C that stops its command: `except KeyboardInterrupt` around `$ make`. The
  exception came twice, and the second one ended the script.
- With a folder in `PATH` that you can't open (root's, after `su`), a program that doesn't exist is
  "command not found", with exit code 127. It was "Permission denied", with 126.
- The errors of a thread's command also show while Tab runs a completion file. They were lost.
- `prsh -c` works with Python 3.11 and 3.12, and `prsh s.prsh | head` ends quietly before 3.14.
- In a command, `@name` next to a sign such as `“`, `…` or `€` is its value: `$ echo “@n” @n€`. It
  was text, or a syntax error.
- A command that is only a comment, `$ # note`, runs nothing. In shell mode, it waited for more.
- A line of Python that starts with a space shows its error at once. It took a second Enter.
- `prsh 2> file` in a terminal reads what you type as a script, as bash does. It stayed at a prompt
  that went to the file.
- Clearer errors for `$ echo $HOME` (write `${HOME}`), `$ make &> log` (write `> log 2>&1`),
  `if $? test -f x:` (put the command in brackets), `$ diff <(ls a) <(ls b)` (write to a file first)
  and `$ cat <<< @list`.

## 0.12.0 (2026-12-25)
- `exit` ends the shell or the script, also in shell mode, where it was "command not found".
  `$(exit 3)` ends it with status 3.
- `$jobs` says whether each job is `running` or `stopped`.
- An error shows the command with quotes where needed, as `-x` does:
  `sh -c 'echo a; exit 3' exited with status 3`. It was `'sh -c echo a; exit 3' exited...`.
- At the prompt, a command run by a `multiprocessing` worker started with the `fork` method leaves the
  terminal to the shell. It ended the shell with `Input/output error`.
- `job.wait()` raises `ShellError` for a job ended by SIGINT (`$(kill -INT @(job.pid))`). It ended the
  script without a message.
- `$(false)` fails and `$?(false)` is `False` also when a script ignores SIGCHLD, or takes the exit
  status itself with `os.wait()`. They passed for successes.
- A script found in `PATH` whose `#!` program is missing says so, with exit code 126, as one run by its
  path does. It was "command not found".
- A file's name can't change the terminal's title or colors through `-x` or an error. Control
  characters show as `?`.
- Enter after a paste of several statements that ends with `for x in y:` adds a line. It was an error.
- prsh started in the background on a terminal by something that has ended gives up. It used a whole
  processor until killed.
- `examples/backup.prsh notes` counts only the archives of `notes`. It also counted those of
  `notes-old`, and could delete the archive it had just made. If you copied it, copy it again.
- `examples/disk-usage.prsh` works when a folder is private, `examples/follow-log.prsh` when a line
  starts with `-`, and Tab after `env ./ru` with `examples/completions/env.prsh`.

## 0.11.0 (2026-12-25)
- **Breaking:** `${NAME}` inside a word is its value, without quotes too, as in
  `$(./configure --prefix=${HOME}/x)`. It was the text `${HOME}`. `@(...)` and `$(...)` work there too,
  where they were syntax errors.
- **Breaking:** without a script file (the prompt, `-c`, stdin), `import` looks in the current folder
  last, so a `random.py` there no longer replaces Python's, nor runs because prsh or Python imports
  that module.
- **Breaking:** globs give what bash gives. `./*` keeps its `./` (a file named `-rf` could become an
  option), `*/` its `/`, `.*` matches the hidden files (it gave `.` and `..`), `dir/**` gives `dir/`
  and the files too, `[[:digit:]]` works, and a file name that isn't UTF-8 no longer crashes prsh.
  `**` doesn't go through links.
- **Breaking:** in `$(echo hey 1> f)`, `1>` is `>`, as in bash. It wrote `hey 1`. Any other number, as
  in `3>`, is a syntax error, except `2>`. So are `2>&1x`, which was read as `2>&1 x`, and a `>` with
  only a comment after it, which wrote to a file named `#`.
- **Breaking:** a script now ends as Python does: what was written to a file left open is saved, its
  threads finish, a `$(cmd |)` still running is ended, and output that can't be written (a full disk)
  is an error, with exit code 120.
- **Breaking:** anything a `for` can loop over, except text, gives one argument per element, as a list
  does: a set, a dict (its keys), a generator. `$(rm @(f for f in files))` gave `rm` the text
  `<generator object ...>`.
- **Breaking:** `${X} = value` converts the value as a command does: `bytes` as they are (it set the
  text `b'...'`), and a list is an error.
- **Breaking:** the stdin of `$(cmd &)` is empty unless redirected, as with `$(cmd |)`. In a script,
  the command read what the script was to read, and at the prompt it was stopped if it read anything.
- **Breaking:** a redirection on `cd`, `jobs`, `fg` or `bg` is an error. It was ignored.
- **Breaking:** `prsh s.prsh | head` ends the script at its next output once `head` is gone, as any
  program. One that also ran commands went on to its end, one that only printed showed a traceback.
- Ctrl-C works while a script's output waits for a slow reader (`prsh s.prsh | less`), while a
  redirection waits for the other end of a named pipe (`$(cat < pipe)`), and during a long `**`.
- Ctrl-C right before a command starts stops it. It only took effect once the command had ended.
- Ctrl-C stops `x = $(cmd)` when `cmd` has ended but left a process that holds its output.
- Ctrl-C while prsh starts ends it quietly, and a bash loop over scripts with it. It could print
  `Fatal Python error`, and the loop went on.
- `prsh -x s.prsh 2>&1 | head` no longer stops the script with a panic.
- Several threads can wait for jobs that fail (`job.wait()`). It could hang the script.
- At the prompt, a command that another thread runs leaves the terminal to the shell, has an empty
  stdin, and Ctrl-C ends it. It froze the prompt.
- A block typed while a command runs works. Its first line ran alone.
- Enter runs a command or a list over several lines whose last line is indented. It took two Enters.
- Python's warnings about a line come once. The prompt also showed them in the middle of the line.
- A program that leaves the terminal non-blocking no longer ends the shell at the next long output.
- `${PWD}` is right from the start. It was the folder of what started prsh, or `None`, after a
  program such as `env -C` or cron.
- The interactive shell starts when its history file can't be read or written, and says so.
- `$(stty ...)` lasts, also from `~/.prshrc`. The prompt undid it after each command.
- A background job that failed says so at the prompt (`[1] exited with status 3`), not `done`.
- `$([ -f x ])` and `$(jq .[] f)` work: a `[` that nothing closes is plain text.
- `$(bc <<< 2*3)` works: a text after `<<<` is no longer a pattern. `""~` is a plain `~`, as in bash.
- `$(true | cd /)` says that `cd` can't be used in a pipeline, not that it isn't found.
- A comment can follow a trailing `&`.
- Tab works on the lines after a comment or after a `\` that ends a line, after a `\` in `'...'`
  (`$(cut -d'\' fi`), and on a program's path after a command such as `sudo` (`$(sudo ./bu`). After a
  syntax error, such as a `;` in the command, it lists nothing.
- Tab types a file's name right when it has a new line in it, and lists other control characters as
  `?`. They reached the terminal, as colors.
- A pipeline with a command that can't start (`$(sleep 60 | nosuch)`) fails at once: the others are
  ended. It waited for them.
- Ctrl-Z also stops the rest of the line, or the loop, that ran the command, as Ctrl-C does.
- Ctrl-D warns when there are jobs left. A second one leaves.
- A script without a `#!` line runs with `sh` in scripts too, as it did at the prompt.
- A script whose `#!` program doesn't exist says so, with exit code 126, instead of "command not
  found".
- `setsid prsh` works, without job control. It never started, and used 100% of a CPU.
- prsh always ends once its terminal is closed. With `setsid` or `nohup`, it could stay and use 100%
  of a CPU.
- Tab on a folder named `~` gives `./~/`, not `~/`, the home directory.
- In an f-string, a quote in a format (`f"{now:%H o'clock}"`), a comment in a `{}` or a `\{` no longer
  breaks the commands after it.
- A value, or a line of `$(cmd |)`, too big for memory raises `MemoryError`, and a value is captured
  even when the system can't start another thread. They ended prsh with a crash message, the
  interactive shell too.
- A traceback shows the lines of `-c` code, as Python's does.
- `prsh --help | true` no longer panics.
- In shell mode, Enter in an open quote or bracket, or after a `\`, breaks the line at the cursor. The
  new line went after the `)`.
- When prsh ends, what started it can read the terminal again (a script that runs prsh, then asks a
  question). It was stopped.
- A background command gets all of a long `<<<` text when the script ends before it. It got 64 KiB.
- A script started through a link finds the modules next to the script itself, as in Python.
- Scripts from Windows work, with their byte order mark and `\r\n` line ends.
- A script in a folder whose name isn't UTF-8 finds the modules next to it, and its `__file__`.
- `sys.excepthook` shows uncaught errors, and `pdb.pm()` finds the last one, as in Python.
- `exit("message")` writes to `sys.stderr`, after what was written there before, as in Python.
- `lambda g=lambda: 1: $(cmd)` gives the command's output. The command ran as a statement.
- Tab after `kill`, `pwdx` or `reptyr` no longer fails when a process ends meanwhile.
- A `~/.prshrc` that can't be read is reported. It was skipped.
- The terminal knows where a command's output ends (OSC 133), and can copy it (foot's
  `pipe-command-output`).
- A program that is found but can't start has exit code 126, as in bash, also with too many arguments.
- Error messages no longer end with "(os error 2)", and `$bg` with two `&`.
- `cd` is faster the first time, and so are globs over many folders (`/nix/store/*/bin/*`).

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
