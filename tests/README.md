# Tests

What the tests check, test by test. Each test's comments say why a step is there.

Run them inside `nix develop`, so they link the flake's Python:

```
nix develop -c cargo test                 # everything
nix develop -c cargo test history         # the tests whose name contains history
nix develop -c cargo test --bin prsh      # the unit tests only
nix develop -c cargo test --test scripts  # one file of tests/
```

There are three kinds of tests:

- [Unit tests](#unit-tests) in `src/syntax.rs` and `src/complete.rs` call the functions directly.
- [`scripts.rs`](#scriptsrs) runs the binary on scripts.
- [`interactive.rs`](#interactivers) types into the shell through a pseudo-terminal.

The one marked "to fix" checks what prsh doesn't do yet: `cargo test` leaves it out, and `cargo test -- --ignored` runs it.

## Unit tests

### `src/syntax.rs`: the translator and the shell parser

- **signs:** every sign (none, `*`, `?`, `!`, `|`, `&`) takes a command in the same three ways (a name, brackets, the rest of the line) and is given to the runtime. `$` and `$|` alone on their line give Python nothing. In a command the signs are text or an error, except in `@(...)`.
- **rest_of_the_line:** where a command after a space ends: at the end of its line, or later after a `|`, a `\`, an open quote or bracket. A `;`, a `)` or a `&` in it is an error. With nothing in it, or only a comment, it is `pass`.
- **names:** where a name ends, after `$`, a sign and `@`, in Python code and in a command, also in a word and in `"..."`. An address's `@`, and a `$` or `@` before anything but a name or a bracket, are text.
- **python_is_untouched:** decorators, `@` as matmul, `$` and `@` in strings, comments and the text of f-strings stay as they are.
- **ends_of_strings:** a string ends where it does in Python (an escaped quote, triple quotes, in an f-string's `{}` the same quotes, a comment, a format and one inside it, a `\{`): a `$` in it is text, one after it a command.
- **statement_or_value:** a command alone on its line runs (output to the terminal), one whose value is used is captured: after `=`, in a list, in a bracket over several lines, after a lambda's `:` (which isn't a block's), with `;`, with a method call. After a `$` or its sign comes a name, a bracket or a space, else it's an error.
- **env_vars:** `${NAME}` becomes an item of `__prsh_env__`, also with `+=`. `${1A}` is an error.
- **cursors:** what Tab completes: the word before the cursor (where it starts, and its command's words without their quotes) or a redirection's file, through quotes, `$(...)`, `$ ...`, signs, `@(...)`, pipes, comments and a `\` that ends a line. A redirection and its file aren't the command's words. A command written `$name`. A Python name. Nothing in a string, in a comment, after a syntax error, or where only an operator can follow.
- **last_words:** the last word of the last command of a history entry for Alt-., as written (quotes, `@(...)`, `$(...)`), also in a line of Python, after a pipe, before a comment, a redirection's file, never the `&1` of `2>&1`, and up to an error. A line without a command has none.
- **slots_and_nesting:** `@name`, `@(expr)` and nested `$(...)` become the call's arguments in order, also inside double quotes and in a word. In `'...'` they are text.
- **lines_are_kept:** a command over several lines, also inside an `@(...)` in the middle of a word, keeps every following line on its line number.
- **error_columns_count_characters:** columns count characters, not bytes, in non-ASCII text.
- **errors:** where in the source each error is: `;`, `&&`, `||`, `2>&1x`, a `>` with only a comment after it, `$()`, a final `&` or `|`, a redirection without a command. An unclosed `$(`, `@(`, quote or triple quote and a final `\` are unfinished, so the prompt continues the line. An unclosed Python string, also one that ends with `\`, is left for Python to report.
- **every_short_text:** every text of up to five pieces that mean something here (`$`, brackets, quotes, `\`, a line end, a null byte, `#`, `|`, `>`..., 3.2 million texts), alone, in a command and in an f-string. Nothing panics, each line stays in its place, a text without `$` stays as it is, an error is somewhere in the text, and a command is read the same again when it runs, with as many values. It is the same command in brackets and after a space. Alt-. finds its last word, or none. The word that Tab completes is the one that the next letter typed goes on with.
- **python_library_is_untouched:** every file of Python's own library stays as it is.
- **pipeline_structure:** the words and redirections the parser makes of a pipeline: a glob kept as text for later, values inside double quotes, an escaped space, `nix#x`, a comment, a word made of text, `${NAME}`, `@(...)` and quoted text.

### `src/complete.rs`: Tab completion

- **file_completion:** all files, folders only (`cd`), and programs for a command typed as a path (`./run`).
- **escaping:** whatever characters a file's name has, what Tab types for it is read as that name.

## `scripts.rs`

Each test runs the real binary (mostly `prsh -c`, also script files, modules and `--check`) in a fresh folder, which is also `HOME`, and checks stdout, stderr and the exit code.

- **scripts_match_python:** about 40 scripts without a command (`$` and `@` in strings, comments and f-strings, decorators, arguments, stdin, tracebacks, syntax errors, warnings, exit codes, threads, exit handlers, closed outputs, a fork, signals) print the same, with the same errors and exit code, as with `python3`, started as a file, on stdin and with `-c`.
- **capture_and_statements:** a captured value loses its final newline, a command alone prints. A command in a list or a lambda, run order, methods on `$name`. Commands still run when Python's `sys.stdout` is closed or `None`.
- **python_values_in_commands:** `@name`, lists, tuples, sets, dicts, generators and ranges spread into arguments, but not `bytes`, a subclass of `str`, an enum's member (the enum itself does) or an object that has any attribute asked of it. `Path`, `@(expr)`, `x@(n)y`. An empty list gives no argument (alone, it is an empty command), a value never globs, a variable's neither, `None` is an error.
- **glued_list_is_an_error:** a list glued to text (`a@(x)`, quoted or not) or put in a variable (`${X} = [...]`) is refused.
- **no_word_splitting:** a value or a captured output with spaces stays one argument.
- **quoting:** single and double quotes, backslash, literal `$`, `@` and backquotes, line continuation, a command over several lines with comments keeping line numbers.
- **the_rest_of_the_line:** `$ cmd` alone, after a `:`, as a value and with `$?`, up to a comment, over two lines after a `|`, a `\` or in a quote.
- **names_end_where_names_end:** `@f.bak`, `--n=@n`, `"n is @n"` and `$pwd+'/x'` need no brackets.
- **names_next_to_any_character**: a character that isn't ASCII and that Python takes in no name (`…`, `“`, `€`, a no-break space) ends the name before it, and the `@` after it isn't an address's. An accent of its own and the signs of other scripts are part of a name.
- **forms_inside_a_word:** commands, `@name`, `@(...)` and `${NAME}` anywhere in a word, quoted or not, several in a row, over two lines, in a file name and in a glob. Text in `'...'`. The `@` of an address (`me@n.com`, `${A}@n`), `a~`, `~me`, `""~`, `a#b`, `HEAD@{1}` and a final `$` or `@` are text. An unset or malformed `${NAME}` there is an error.
- **environment:** `${FOO}` read, set, `+=`, `None` unsets. Children see it. `${0}` and `${1}` are the script's arguments, read-only. `bytes` are set as they are. An unset variable in a command is an error, and `del` is refused.
- **globs_and_tilde:** `*`, `?`, `[ab]`, `**`, quoted globs are text, `@dir/*.txt`, `~`, also without `HOME`. A glob that matches nothing is an error. A folder that the user can't read isn't one, as in bash.
- **globs_keep_dot_slash:** `./*` gives `./-l`, not `-l`, which a command would read as an option.
- **double_star_stays_out_of_symlinks:** `**` doesn't go down through a link, one that leads out of the folder or back into it.
- **globs_match_as_in_bash:** 65 patterns give the same words in bash and prsh, in a folder with hidden files, links, spaces, a name starting with `-`, special characters, `é` (one character for `?`) and a name that isn't UTF-8. A `[` that nothing closes, or only after a `/`, is text.
- **random_commands_match_bash:** 400 random commands (quotes, globs, `~`, variables, comments, a redirection or a pipe) pass the same words, write the same files and succeed or fail as in bash. prsh may refuse one, never give it another meaning. They are the same ones each time: `SEED=2 cargo test random` tries others.
- **numbers_in_redirections:** `1>` and `1>>` are `>` and `>>`. `3>`, `12>`, `0<` and `2<` are errors, as are `1>&2`, `2>&2`, `2>&1x` and `2>&10`. `echo 1 > f` and `echo a1> f` write the digit.
- **pipes_and_redirections:** `|`, `>`, `>>`, `<`, `2>`, `2>>`, `2>&1`, `<<<` with a value, with a text that isn't a pattern (`2*3`), a big here-string, a slot as a file name, the order of `2>&1 > file`, `2>&1` alone, bytes. Two file names are an error.
- **a_long_text_for_a_background_command:** a background command (`setsid -f`) gets a million bytes of `<<<` text, although it reads them after the script ended.
- **a_here_string_that_ends_its_line:** `<<<` ends a text with a newline, but adds none to one that has it.
- **a_value_too_big_for_memory:** `x = $(cat /dev/zero)` raises `MemoryError` once memory is full, and ends `cat`.
- **reader_that_stops_early_is_not_a_failure:** when prsh's own reader is gone (`prsh s.prsh | head`), the command writing to it ends and the script goes on, as in bash.
- **a_reader_gone_stops_the_script:** the script itself ends at its next output, of SIGPIPE and without a message, whether it only prints or also runs commands. The error of a pipe of its own is shown.
- **older_pythons:** `-c` works without `linecache._register_code`, which Python 3.12 lacks, and a script whose reader is gone ends quietly also when a second `flush` succeeds, as before 3.14.
- **ctrl_c_before_a_command:** a Ctrl-C that reaches only prsh, just before a command starts, ends that command too.
- **every_system_call:** `strace` sends a Ctrl-C at each system call that prsh makes for a script, from its start to its end, about 700. prsh ends quietly each time, having done what came before, and a pattern looks in no other folder. Then each call that can fail does, from the script's opening on, one at a time (too many open files, no memory, a read error...): the output is the same, or prsh says what failed and doesn't exit with 0.
- **ctrl_c_as_a_stream_ends:** a Ctrl-C that comes as a stream's output ends, when its command has already ended, comes before the command's failure.
- **a_slow_folder_stops_no_other_thread:** Python's other threads go on while a pattern reads a folder that takes a second.
- **ctrl_c_with_a_slow_reader:** Ctrl-C, or the script's own handler of another signal, stops a script whose output waits for a reader that doesn't read.
- **a_reader_of_messages_gone:** when nothing reads stderr, `-x`, `exit('bye')`, `--check` and a bad option change nothing else: same output, same exit code.
- **ctrl_c_while_a_named_pipe_opens:** Ctrl-C stops `$(cat < pipe)` when nothing writes to the pipe.
- **commands_get_default_signals:** children have no blocked or ignored signals.
- **an_ignored_sigchld_is_not_inherited:** prsh started with SIGCHLD ignored still gets exit statuses.
- **long_failed_commands:** a long command in an error message has its quotes and is cut on a character boundary.
- **ctrl_c_during_a_command:** Ctrl-C stops the script, also when the command handles it and ends well or fails, and when the script has a handler of its own, which runs too. What the script's own handler of another signal raises comes before the failure of the command that the signal ended. A script that ignores Ctrl-C goes on. One with `asyncio` cleans up and ends quietly.
- **a_handler_waits_for_the_command:** a script's own handler of a signal runs once the command has ended, as bash's `trap`, but at once in `job.wait()` and in a loop over a stream.
- **background_commands_are_collected:** finished background commands leave no zombies.
- **nothing_grows:** 23 kinds of commands (text, lists, jobs, streams, pipes, redirections, variables, failures), 660 times each, leave no memory, to the byte, no open file and no process.
- **success_as_a_bool:** `$?` gives `True` or `False`, also for `cd`. A command that can't start still raises (127, 1). Ctrl-C raises `KeyboardInterrupt`.
- **a_list_of_lines:** `$*` cuts lines as Python's `splitlines` does, also at a lone `\r`, a form feed or a vertical tab (a new Python that cuts elsewhere would show here). Blank lines stay, but not at the end, and no output gives an empty list. Its lines go back into a command as one argument each, also blank ones and those that aren't UTF-8. A failure raises before the loop starts.
- **a_whole_result:** `$!` gives the output, the errors and the exit code, true if the command succeeded: a signal's code, a pipeline's errors and first failure, redirected errors, errors written to `/dev/stderr`, a million bytes of both at once, a process left behind that isn't waited for, `cd`. It comes as soon as the command has ended. A command that can't start still raises, and so does Ctrl-C.
- **background_jobs:** `$&(cmd)` gives a job: `running`, `pid`, its `repr`, `wait()` twice raising the status kept after it was collected. A pipeline's pid is its last command's. `kill()` of a pipeline and of a stopped job (143). Ctrl-C stops `wait()` but not the job. Several jobs at once.
- **kill_after_the_end:** `job.kill()` once the command has ended doesn't end what it left behind, whatever looked at the job before.
- **jobs_end_with_prsh:** at the end of a script, `exit`, Ctrl-C, SIGTERM, SIGHUP, SIGQUIT and a crash (a full stack), all that prsh still runs ends before it: a job that ignores SIGHUP, what jobs started (also in a session of its own, or once its parent has ended), what Python's `subprocess` started (also one that ends only when prsh closes its files), the job of a thread, and the command or stream that the script waits for. What `setsid -f` starts and what a finished command left behind stay. Another signal right after the first changes nothing. After `kill -9`, only the jobs end. prsh says how many jobs were left, unless a signal ended prsh.
- **where_it_crashed:** `PYTHONFAULTHANDLER=1` says where a script crashed, as with python3.
- **a_job_that_refuses_to_end:** a job that catches SIGTERM and goes on gets it once, also after `kill()`, then is killed after 10 s, at the end of a script and when SIGTERM ends prsh. So is a process that a job started, when its parent has ended. Signals that prsh gets meanwhile change nothing. prsh leaves after 10 s when it may not signal a process, as another user's.
- **jobs_that_do_not_end_yet:** a job goes on when a forked process ends, or the thread that started it, and when prsh gets a signal that doesn't end it (SIGWINCH, SIGHUP under `nohup`...). Nothing is said of one that `kill()` has ended.
- **a_child_of_the_caller_goes_on:** in bash, `prsh s.prsh > >(sort > f)` doesn't end `sort`, also when a signal ends prsh. prsh's own job ends.
- **an_end_without_proc:** where `/proc` lacks the files that prsh needs, it ends at once, and the kernel ends the job.
- **streams:** `$|(cmd)`: lines as they come, without `\n` or `\r\n`, blank lines and a last line without `\n` kept, bytes that aren't UTF-8, an empty stdin unless redirected, starting at once, a failure after the last line (pipefail too), every command of the pipeline ended and waited for after `break` or when the value goes away, one that ignores SIGTERM ending at its next write, Ctrl-C (also during the final wait, after which the next call still raises its failure, once), a Ctrl-C at the end of a script exiting with 130, the errors (a builtin, not found) and `-x`. Alone on its line, its output goes to the terminal.
- **failures_are_exceptions:** `ShellError` with `code`, `cmd` and `out` (the partial output). Pipefail, not found (127), not executable (126), killed by a signal (137), too many bytes of arguments (126), a redirection that fails, `cd`, each with the system's words, without Rust's "(os error 2)".
- **exit_codes:** an uncaught `ShellError` exits with its code. `suppress`, Unicode. Ctrl-C exits with 130 and prints nothing, a caught `KeyboardInterrupt` goes on.
- **a_private_folder_in_path:** with a folder in `PATH` that prsh may not open, a mistyped command is "not found" (127), as in bash. A path in that folder, or a file of `PATH` that can't run, is denied (126).
- **a_custom_excepthook:** `sys.excepthook` shows an uncaught error in place of the traceback, and the exit code stays the error's.
- **open_files_are_written_at_exit:** a file left open gets what was written to it, at the end, after `exit(3)` and after an error.
- **a_full_disk_is_an_error:** `print` to `/dev/full` says so and exits with 120, as Python does.
- **a_reader_gone_at_exit:** output whose reader is gone (`prsh s.prsh | head`) isn't an error, also when it goes while the end of the output waits for it.
- **a_log_is_in_order:** in `prsh s.prsh > log 2>&1`, what a script printed comes before the error, or the text of `exit('...')`, that ends it, as with python3.
- **an_open_stream_ends_with_the_script:** a `$|(cmd)` still open at the end is ended.
- **a_script_without_an_interpreter_line_runs:** a script without `#!` runs with `sh`, alone and in a pipeline.
- **a_missing_interpreter:** a script whose `#!` names a missing program exits with 126 and says so, not "command not found".
- **a_quote_in_an_fstring_format:** `f"{5:'>4}"` and `f"{d:%b'%y}"`, also as a format inside another, open no string, so the commands after them work.
- **commands_in_an_fstring:** commands and `${NAME}` in an f-string's `{}` and in its format, over several lines too, with the same quotes inside. The rest of it is text (`{{$n}}`, a `$` in a format).
- **syntax_errors_show_the_users_line:** `;`, `&&`, `||`, `<<`, `$` alone, `$()`, `$?./run`, `print($ ls)`, a final `|` or `&`, `&>`, `|&`, `<(ls)`, `` `date` `` and `$'\t'` (what to write instead), a command before a `:`, an unclosed quote, a `(`, a redirection without a file, also before a comment, `${}`, a variable set as in other shells (`$ A=1 env`, `$ x = 3`), Python after the `$ `, Python errors, an f-string's `{}`, `$(echo hi)print(1)`, each with the user's line and where the error is in it.
- **errors_say_what_to_write:** `$ grep = f`, `$ echo @len(x)`, `$ echo @x[0]` and `$ echo $user` say how to write it.
- **tracebacks_show_the_users_line_unmarked:** the lines are the user's, also with `-c`. No `^^^` under a translated line, kept under the others.
- **marks_in_a_python_module:** the lines of a `.py` module keep their `^^^`, also in python3 afterwards, which reads the `__pycache__` that prsh wrote.
- **cd_imports_nothing_from_the_folder:** `cd` runs no Python module of the folder it goes to (`pathlib.py`, `os.py`).
- **cd_and_jobs:** `cd` sets `PWD` and `OLDPWD`, `cd -`, `cd` alone goes home. Builtins can't be in a pipeline (first or last), be redirected or run with `$&`. Two folders, and `cd -` without `OLDPWD`, are errors. `jobs` is an error in a script, which never prints `[1] pid`.
- **cd_through_a_link:** `cd link`, then `cd ..`, goes to the folder that holds the link's target, as Python's `os.chdir`.
- **script_files_stdin_and_imports:** importing a `.py`, `__name__`, `__file__`, `${1}`, a script on stdin whose commands read the rest of stdin, `-` arguments, `--help`, `--version`. Bad options exit 2 (`-y`, `-xy`, `-c` alone, `-i` without a terminal, `--check` without files, a missing file).
- **a_link_to_a_script:** a script started through a link imports the modules next to the script itself. `__file__` and `${0}` are the link's.
- **scripts_that_are_not_text:** a file that isn't UTF-8 is refused (2), as is one on stdin (1) and one with a null byte. A comment that Python would take for the name of an encoding (`# Video encoding: h264`) changes nothing.
- **files_from_windows:** a script and a module with a byte order mark and `\r\n` line ends mean the same as without: continued lines, a quote over two lines, a comment, the line of an error.
- **trace:** what `-x` prints, how options combine, `--norc`, its order with Python's buffered output, nothing without `-x`.
- **norc:** with `--norc`, nothing of `PYTHONPATH` and `~/.local` runs as Python starts, as with `python3 -I`.
- **random_traced_commands:** 300 commands made of random characters: the lines that `-x` prints, run again, give the same words, the same input and the same lines. `SEED=2 cargo test random` tries others.
- **prsh_modules:** `import` finds `name.prsh` after `name.py`, also in a folder of `PYTHONPATH`, tracebacks and syntax errors name its lines, without those of Python's own imports, no `__pycache__` for it.
- **a_module_is_no_python_file:** the loader of a `.prsh` module isn't one of Python's own for `.py` files, or pytest would read it as Python.
- **a_script_named_as_a_python_module:** a script `copy.prsh` isn't run for Python's `copy`, which Python itself imports to show a traceback.
- **reloading_a_module:** `importlib.reload` takes a `.prsh` module as it is now, and its tracebacks show the new lines.
- **the_debugger:** `breakpoint()` in a script shows its lines as they are written, and `next` runs a command.
- **check_and_translate:** `--check` runs nothing and reports prsh and Python errors with file and line. `--translate` prints the Python. `--check` alone exits 2.
- **translate_into_a_closed_pipe:** `--translate` whose reader is gone stops quietly, with status 0.
- **help_into_a_closed_pipe:** `--help` and `--version` whose reader is gone stop quietly, with status 0.
- **examples_are_valid:** `--check` on every file of `examples/`, and on the README's Python blocks.
- **tutor_needs_the_interactive_shell:** `examples/tutor.prsh` run without `-i` says how to start it, and deletes its folder.
- **completion_links_are_listed:** the shared completion files listed in `examples/README.md` are the symlinks in `examples/completions`.
- **bytes_that_are_not_utf8_survive:** captured output that isn't UTF-8 goes back into a command unchanged.
- **nesting:** `$(...)` inside `@(...)` inside `$(...)`, at several levels.
- **threads_at_once:** 16 threads, each with commands of every kind: all get their own output and failures, and no open file or process is left.
- **failing_jobs_in_threads:** threads that each wait for a failing job of their own all get its failure, and the script ends.
- **a_failing_job_looked_at_by_another_thread:** `job.running`, read by a thread right as the job fails, doesn't make its `wait()` lose the failure.
- **ctrl_c_with_a_process_left_behind:** Ctrl-C stops the wait for a value whose command has ended, but left a process that holds its output open.
- **a_ctrl_c_that_ends_the_command:** the same when the command ends of this Ctrl-C.
- **waiting_costs_nothing:** prsh isn't woken up regularly while it waits for a command that has closed its output.
- **stdin_of_a_background_command:** a background command has an empty stdin, so it doesn't read the script's.
- **pwd_at_the_start:** `${PWD}` is the current folder when the environment has none, or another.
- **a_message_at_the_exit:** `exit("message")` comes after what was written to `sys.stderr` before it.
- **a_lambda_in_a_lambda:** the `:` of a lambda in another one's parameters doesn't start a block.
- **a_folder_that_is_not_utf8:** a script in such a folder has its right `__file__`, and imports the modules next to it.
- **a_line_too_big_for_memory:** a stream's line that never ends is an error, as such a value is.
- **a_script_that_fills_memory:** a script that keeps small things until no memory is left ends, as in Python.
- **completing_kill:** Tab after `kill` lists the user's processes, also when one ends meanwhile.
- **a_missing_interpreter_on_the_path:** a script found in `PATH` whose `#!` program doesn't exist says so, with exit code 126.
- **a_job_ended_by_sigint:** `job.wait()` raises `ShellError` for a job that SIGINT ended, and the script goes on.
- **a_lost_exit_status:** a command whose exit status something else took (SIGCHLD ignored by the script) isn't a success.
- **control_characters_in_messages:** a file's name with escape sequences doesn't reach the terminal through `-x`, a failure or a redirection's error.
- **backup_example:** `backup.prsh notes` deletes old archives of `notes` only, not of `notes-old`, and never the one it just made.
- **disk_usage_example:** `disk-usage.prsh` shows what `du` could read when a folder is private.
- **completing_env:** Tab after `env ./ru` lists files.
- **exit_builtin:** `exit` with and without a status, in a function, as a value, with `$?` and in a `try`, always runs the exit handlers. Anything but one number, or a pipeline, is an error.

## `interactive.rs`

Each test starts prsh in a pseudo-terminal, in a fresh folder that is also `HOME`, types keys and waits for what a user would see. A line being typed is read from the screen, which the `vt100` crate keeps as a terminal does, since the line editor only sends what changed in it. One test types the same keys into bash. The harness answers the line editor's cursor position requests from that screen, and types only once the line editor reads, so the tests also pass on a slow machine.

- **everyday_session:** a captured value shows at the prompt. Blocks indent by themselves and an empty line runs them. A complete line runs on the first Enter wherever the cursor is, an unfinished one gets a new line after the cursor's. Captured commands keep the terminal as stdin. `~/.prshrc` is read. Output without a final newline shows before the prompt. A failing command shows its error, which `pdb.pm()` then finds, and the shell goes on. Ctrl-C drops a half-typed line. Lines typed faster than they run are all kept. A folder's name can't send escape sequences. `exit(3)` exits with 3, and `~/.prsh_history` is private (0600).
- **ctrl_c_and_ctrl_z:** Ctrl-C ends a command, Ctrl-Z stops it, `jobs` lists it with its process ID, and `fg`, `fg 1` or `fg %1` resumes it. Ctrl-Z and Ctrl-\\ don't stop the shell while it runs Python. Programs get default signals. A stopped pipeline whose first command failed still fails once resumed. A job stopped again keeps its number, and a wrong number is an error. A background job says when it's done, also when its line went on, or how it failed. `$?(...)` shows its value. Ctrl-Z does nothing to a command whose output Python reads. A job shows as `[1] pid` and can be waited for after it's reported done. Its `kill()` also ends what its commands started. A prsh whose output is captured reads a script from the terminal.
- **a_value_without_a_thread:** `x = $(cmd)` works with too little memory left to start a thread.
- **a_failed_start_does_not_wait:** `$&(sleep 15 | nosuch)` and the same with `$|` fail at once, without waiting for `sleep`.
- **a_value_from_a_program_that_stops_itself:** a command that stops its whole process group, as `fzf` did on Ctrl-Z, goes on at once when Python reads its output.
- **ctrl_z_in_a_pager:** Ctrl-Z stops a command that gives `True` or `False` (`$?(git log)`), as `if cmd` in bash. Undone, it would hang the shell: the pager stops later than `git`.
- **ctrl_z_stops_the_line:** after Ctrl-Z the rest of the line doesn't run, and `fg` still resumes the command. Code that catches the stop prints after its message. `bg` resumes the command in the background.
- **started_in_the_background:** a background command has an empty stdin. `$&(prsh < /dev/tty)` waits for `fg` before it takes the terminal.
- **the_terminal_goes_back:** after prsh, the `sh` that started it still runs, though what a script left in its process group has ended, and it reads the terminal. A stopped editor, or one in the background, has the terminal in between, to set it back as it ends. A process that prsh forked (`os.fork()`) doesn't give it back as it ends.
- **a_script_in_the_background_takes_no_terminal:** a script that ends in the background doesn't take the terminal from the shell for a program that stopped.
- **the_output_of_a_job_stays:** what a background job prints while a line is typed stays on the screen, as in bash.
- **ctrl_d_with_a_job:** the first Ctrl-D warns when a job is left, stopped or running, a second one right after leaves. A command in between starts over.
- **no_controlling_terminal:** `setsid prsh` starts and runs commands, without job control.
- **errors_in_a_file**: `prsh 2> file` reads the terminal as a script, as bash does, since the line editor draws on stderr.
- **the_terminal_is_gone:** once its terminal is closed, prsh ends without a signal that says so (SIGHUP ignored, or not sent since it isn't the controlling terminal): at its prompt, while it waits to know where the cursor is, and in the background.
- **the_terminal_is_gone_during_a_command**: the same while a command runs, when a job ended meanwhile, which the next prompt would say.
- **jobs_end_with_the_window:** a job, what it started and a stopped editor end when the window is closed, and after `exit`, which says so. What `setsid -f` starts stays.
- **a_job_of_a_script_has_no_terminal:** in a script started from a terminal, a job that asks there fails at once. Ctrl-C stops the command that the script waits for, not the job, and a script that catches it goes on.
- **a_redirected_command_gets_the_terminal:** a command whose stdin is a file has the terminal before it starts, on a single processor too.
- **prsh_imports_nothing_from_the_current_folder:** the shell's own imports (for a syntax error, a traceback) never run a module of the current folder. The user's `import` does.
- **completing_a_folder_named_tilde:** Tab on a folder named `~` gives `./~/`, not the home directory.
- **completion:** commands, prsh's own too, then files, a space after a single candidate, the shared prefix of several. Escaping, a name's control characters shown as `?`, folders ending with `/`, a line that a `\` continues, the menu not moving the line, Tab, arrows, Ctrl-N, Ctrl-P and Enter in the menu, over several rows too, quotes and `~`. Only programs and folders for a command typed as a path. Nothing in a string, a comment, a missing folder, for an unknown name or after a call. Python names (one with vowel signs too) and attributes, those that start with `_` only once it is typed. `@name` in a command, also as the command, and a bare `@` listing the session's own names.
- **the_list_closes_after_its_word:** typing past the word that Tab completes closes the list, and Enter then runs the line.
- **editing_keys:** Ctrl-A and Home, after the line's `$ `, then before it, and at the start of a line without one, a block's too. Ctrl-E, End, arrows, Ctrl-W, Alt-Backspace, Ctrl-U, Ctrl-K, Ctrl-D, Delete, Ctrl-Y, Alt-B, Alt-F, Ctrl-Left, Ctrl-Right, Up, Ctrl-L. Ctrl-W cuts a whole path, and Alt-Backspace its last part. In a block, Ctrl-U cuts only its line. Ctrl-Z undoes, the cursor's place too, also after a move, and Ctrl-G redoes. The keys of a line are sent all at once, and none is lost.
- **last_word:** Alt-. puts the last command's last word at the cursor, in a command or in Python. Pressed again, the one of the command before takes its place, skipping lines without a command, and past the oldest it stays. A changed line, or a cursor that moved, starts again from the newest command, the session's, even with the cursor back in the same place.
- **reverse_search:** Ctrl-R, Enter takes the match into the line and the next Enter runs it. Ctrl-R again goes to older matches, skipping duplicates. A failed search recovers with Backspace. Ctrl-G gives back the line typed before the search. A block comes back with its lines. The session's lines are searched too, and are in `~/.prsh_history` at once.
- **history:** Up and Ctrl-P go through every line, commands, Python and blocks, whatever is typed. Down and Ctrl-N come back to what was typed. Lines of prsh 0.12 run. In a block, Up goes to its other lines first, then on to the older ones, also after a Down.
- **a_recalled_block_runs_again:** Up on a block, then Enter twice, runs it again, and history keeps no empty line. In a string of the block, an empty line is one line more.
- **history_while_editing:** one press of Up or Down is one line, also after the cursor moved, an edit, Page Up or Page Down, with text selected, after Ctrl-Z, and after a Tab that found nothing. A line that was edited stays so until Enter.
- **keys_in_a_search:** in Ctrl-R's search, any other key takes the line found, then does its work (Up, Down, Page Up, Page Down, moves, Ctrl-W, Alt-., Ctrl-Z). Up and Down go on from that line, also once Enter took it and after an edit, and what was typed comes back after the newest line. After Ctrl-G, Esc or a search that found nothing, Up starts from the newest line.
- **random_history_keys_match_bash:** after 100 rounds of random keys (Up, Down, Page Up, Page Down, moves, edits, pastes, some after a Ctrl-R), the line and the place of the cursor are the same as in bash. `SEED=2 cargo test random` tries others.
- **random_keys_in_blocks:** after each of 160 rounds of random keys (moves, edits, Enter, Ctrl-R, Ctrl-Z, Alt-., pastes) through lines and blocks, the prompt still runs a line. `SEED=2 cargo test random` tries others.
- **random_keys_are_drawn_right:** after each of 120 rounds of random keys (moves, edits, Up, Down, pastes, wide characters, four prompts), typed one by one, the screen and the cursor are the same as when Ctrl-L draws all again. `SEED=2 cargo test random` tries others.
- **a_window_of_any_size:** in a window of no size, of one column, of one row or of 300 rows, a long line, a block, the list of files and a search don't stop the shell.
- **blocks_and_paste:** indentation follows the block, Backspace leaves a nested one, an open bracket continues the line, also after a blank one. A paste is inserted as typed, without extra indentation, and each of its lines shows its value. A syntax error in a paste stops all of it and names its line. Enter on an empty line in the middle adds one line.
- **a_command_that_ends_with_a_colon:** after `$ echo to @host:` in a block, the next line keeps its indentation.
- **an_empty_line_in_open_brackets:** Enter on an empty line adds a line after it when the rest can't run yet.
- **interactive_after_a_script:** `-i` runs the script, then the shell, even after Ctrl-C, with the script's names and arguments and without `~/.prshrc`. `-x` goes on. The script's background command is collected. The shell's exit code is the last command's.
- **a_completion_file_that_prints:** what a completion file's command prints isn't shown.
- **program_completions:** completion files, with fake ones. A file is loaded once, gets the words up to the cursor, and its candidates are filtered, sorted, deduplicated and escaped (the list shows them as they are), with no space after `=` or `:`. Its commands leave the terminal as it was, read nothing from it and print no errors on it. Redirections are left out of the words. `~/.config` comes before each absolute folder of `XDG_DATA_DIRS`, and a relative one is ignored. `XDG_CONFIG_HOME` takes the place of `~/.config`. An error shows its traceback once, then files are completed. Ctrl-C stops a slow command or loop without a traceback and isn't left pending, and a load stopped that way is tried again. The next key doesn't run it again. Ctrl-\\ doesn't kill. `prsh_complete`, also without words (every command), for a program's path and for a command inside another, and its recursion ending in one `RecursionError`. prsh's own commands (`cd`, `fg`, `bg`, `prsh`). `--norc` loads none.
- **example_completions:** the example files that serve many programs (ls, docker, terraform, ansible, flask, sops, ping, python for pydoc) and git's, each copied under the name of a fake program that answers as the real ones do (`--help`, cobra, `complete -C`, argcomplete, click, urfave/cli) and checks how it was asked.
- **files_in_the_git_example**: git's example gives files when no branch starts like the word, and after `--`, one with an accent as it is.
- **ctrl_z_in_a_completion:** Ctrl-Z during a completion file's command doesn't stop it, which would hang the shell, and the key typed after a Ctrl-C doesn't run it again. Checked in a prsh started from prsh, since the kernel drops Ctrl-Z for a terminal's first shell.
- **exit_in_prshrc:** `exit()` in `~/.prshrc` runs the exit handlers and shows what was printed.
- **without_the_users_files:** with `--norc`, no `~/.prshrc` and a history in memory only. What is typed works as ever.
- **no_home:** with a relative `HOME`, no `.prshrc` and a history in memory only, never the current folder's.
- **a_home_behind_a_link:** a `HOME` that goes through a link is `~` in the prompt.
- **terminal_marks:** what the terminal is told: where the prompt starts, where a command's output starts and ends (OSC 133), the host and the folder (OSC 7, with a space in its name) and the title.
- **files_that_cannot_be_read:** with a `.prshrc` or a history file that isn't UTF-8, or a read-only history, the shell says so and starts. Up finds the old commands when they can be read, and the session's. A read-only history file stays so.
- **a_deleted_history_file:** a history file that a command deletes comes back readable only by the user, and not when the shell ends.
- **terminal_settings:** what `stty` changes stays, also from `~/.prshrc`, but not what a command that failed changed.
- **typed_text_has_no_color:** what is typed has the terminal's own color, and what is selected is reversed.
- **ls_colors_changes:** a change to `LS_COLORS` shows at the next Tab. The list has no other colors.
- **enter_in_a_command:** in an open quote, `@(` or `$(`, or after a `|` or a `\`, Enter adds a line.
- **a_space_kept_at_the_end:** a command that ends with `\ `, as Tab writes a name that ends with a space, runs with that space, and one that ends with a `\` and an empty line runs.
- **commands_and_python:** each new line starts with `$ `, for a command. Without it (two Backspaces, Ctrl-U) the line is Python, and typed again it is a command. With one Backspace, brackets or a sign, each sign showing its value. A pasted command may have a `$ ` or a sign of its own. An error shows the line as it is on the screen. Enter on nothing, or after a bare `$ `, does nothing, Ctrl-D there leaves, and elsewhere deletes. The history has each line as it was run.
- **a_comment_after_the_dollar**: nothing after the `$ `, or only a comment, runs nothing: first in a paste, and for a command kept for later, which Up gives back.
- **a_space_before_python**: a line alone that starts with a space is an error at the first Enter.
- **streams:** `$|(cmd)` at the prompt: lines as they come, an empty stdin, what a command prints as it ends shown before the prompt, Ctrl-C ending it and what it started, Ctrl-C during the wait for one that ignores SIGTERM, one that asks on the terminal failing at once, nothing in `jobs` or for `fg` and no job message afterwards.
- **tutor:** `examples/tutor.prsh` at the prompt: each lesson's answer typed in turn, a wrong one leaving the lesson as it is, the usual prompt after the last, its folder deleted at the exit.
- **custom_prompt:** `sys.ps1` and `sys.ps2`, a failing prompt (its traceback, then the default), Ctrl-C while a slow prompt is computed, the menu with a prompt without a trailing space.
- **a_prompt_with_readline_marks**: the marks `\001` and `\002` around a prompt's colors take no place.
- **a_final_backslash:** a Python line that ends with `\` goes on with the next one.
- **a_command_in_a_thread:** a thread's command leaves the terminal to the line editor, and has no input. Commands of a pool of threads end on Ctrl-C, and Ctrl-Z does nothing to them, nor to their streams. Checked in a prsh started from prsh, where the kernel doesn't drop Ctrl-Z.
- **a_command_in_a_thread_during_tab:** the errors of a thread's command show, also while Tab runs a completion file.
- **an_old_place_of_the_cursor:** when the terminal says where the cursor is too late, or to a program that has ended, the next prompts don't go over the output above.
- **an_unknown_answer_of_the_terminal** (to fix): an answer of the terminal that the line editor doesn't know doesn't stop the keys.
- **ctrl_c_with_a_process_left_behind:** the same as in `scripts.rs`, at the prompt, also when the command ends of this Ctrl-C.
- **one_warning:** Python's warning about a typed line comes once.
- **enter_after_an_indented_line:** a command or a list over several lines runs at the first Enter, also when its last line is indented.
- **a_terminal_left_non_blocking:** after a program that leaves the terminal non-blocking, a long output is written whole and the shell goes on.
- **tracebacks_show_the_typed_lines:** a traceback at the prompt shows the lines typed, each from its own input.
- **fg_in_a_thread:** `fg` in a thread is an error, as the line editor has the terminal.
- **properties_during_tab:** Tab reads an object's properties: what their commands print doesn't go over the line, and Ctrl-C stops one that takes too long.
- **keys_while_a_list_is_open:** Alt-., Ctrl-A and Ctrl-D close Tab's list, then do their work.
- **a_first_start:** the terminal is asked to mark what is pasted, and nothing is said of a missing `~/.prshrc`.
- **typed_ahead:** what is typed while a command runs, over several lines too, is taken as at the prompt.
- **alt_dot_and_unfinished_commands:** Alt-. takes the words up to the error of a command of the history that isn't whole.
- **a_block_that_is_an_error_so_far:** in a block typed line by line, a line that is an error so far (`nonlocal count` before `count` is set) doesn't end it.
- **commands_of_a_forked_worker:** the commands of a `multiprocessing` worker leave the terminal to the shell.
- **a_paste_that_ends_with_a_colon:** Enter after a paste of several statements that ends with `for ...:` adds a line.
- **started_in_an_orphaned_group:** prsh ends when it is in the background and nothing can bring it back, rather than ask for the terminal forever.
- **jobs_says_what_is_stopped:** `$jobs` shows `stopped` for a pipeline stopped by Ctrl-Z and for a background command that reads the terminal, and `running` after `bg`.
- **leaving:** `exit 5` leaves with status 5, Ctrl-D on an emptied line with 0.

## Not tested

- The VS Code grammar in `editors/vscode/`.
- Speed: the Performance section of the README is measured by hand.
