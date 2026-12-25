# Tests

What the tests check, test by test. Each test's comments say why a step is there.

Run them inside `nix develop`, so they link the flake's Python:

```
nix develop -c cargo test                 # everything
nix develop -c cargo test shell_mode      # the tests whose name contains shell_mode
nix develop -c cargo test --bin prsh      # the unit tests only
nix develop -c cargo test --test scripts  # one file of tests/
```

There are three kinds of tests:

- [Unit tests](#unit-tests) in `src/syntax.rs` and `src/complete.rs` call the functions directly.
- [`scripts.rs`](#scriptsrs) runs the binary on scripts.
- [`interactive.rs`](#interactiversrs) types into the shell through a pseudo-terminal.

## Unit tests

### `src/syntax.rs`: the translator and the shell parser

- **whole_commands:** where a `$(...)` or `$word` ends, through nested `$(`, quotes, brackets and method calls (`$ls.split(') ')`), and the text that isn't a command.
- **python_is_untouched:** decorators, `@` as matmul, `$` and `@` in strings, comments and f-strings stay as they are.
- **ends_of_strings:** a string ends where it does in Python (an escaped quote, triple quotes, in an f-string's `{}` the same quotes, a comment, a format and one inside it, a `\{`): a `$` in it is text, one after it a command.
- **statement_or_value:** a command alone on its line runs (output to the terminal), one whose value is used is captured: after `=`, in a list, in a bracket over several lines, after a lambda's `:` (which isn't a block's), with `;`, with a method call.
- **success_as_a_bool:** `$?(...)` and `$?word` give the status mode, as a statement or a value. Inside a command `$?` is an error, except in quotes.
- **streams:** a trailing `|` gives the stream mode, after a pipeline and before a comment too. It is an error alone on its line, with `$?` or `&`, inside another command and with no command before it.
- **env_vars:** `${NAME}` becomes an item of `__prsh_env__`, also with `+=`. `${1A}` is an error.
- **cursors:** what Tab completes: the word before the cursor (where it starts, and its command's words without their quotes) or a redirection's file, through quotes, `$(...)`, `$?(...)`, `@(...)`, pipes, comments and a `\` that ends a line. A redirection and its file aren't the command's words. A Python name. Nothing in a string, in a comment, after a syntax error, or where only an operator can follow.
- **last_words:** the last word of a history entry for Alt-., as written (quotes, `@(...)`, `$(...)`), after a pipe, after `;` (the last command's), before a comment, a redirection's file, never a trailing `&` or `|` nor the `&1` of `2>&1`. A line that doesn't start with a command (`x = $(ls)`) or doesn't end with one (`$ls.splitlines()`) has none.
- **slots_and_nesting:** `@name`, `@(expr)` and nested `$(...)` become the call's arguments in order, also inside double quotes. Inside a word only the forms with brackets do: `me@x`, `'@(y)'` and the second `$` of `$f$g` are text.
- **lines_are_kept:** a command over several lines, also inside an `@(...)` in the middle of a word, keeps every following line on its line number.
- **error_columns_count_characters:** columns count characters, not bytes, in non-ASCII text.
- **errors:** where in the source each error is, also in a `$word`: `;`, `&&`, `||`, `$ ls`, `2>&1x`, a `>` with only a comment after it, `$()`, a redirection without a command. An unclosed `$(`, `@(`, quote or triple quote and a final `\` are unfinished, so the prompt continues the line. An unclosed Python string, also one that ends with `\`, is left for Python to report.
- **every_short_text:** every text of up to five pieces that mean something here (`$`, brackets, quotes, `\`, a line end, `#`, `|`, `>`..., 2.5 million texts), alone, in a command and in an f-string. Nothing panics, each line stays in its place, a text without `$` stays as it is, an error is somewhere in the text, and a command is read the same again when it runs, with as many values. Alt-. finds its last word, or none. The word that Tab completes is the one that the next letter typed goes on with.
- **python_library_is_untouched:** every file of Python's own library stays as it is.
- **pipeline_structure:** the words and redirections the parser makes of a pipeline: a glob kept as text for later, `${NAME}` and `@(...)` inside double quotes (where `@name` is text), an escaped space, `nix#x`, a comment, a word made of text, `${NAME}`, `@(...)` and quoted text.

### `src/complete.rs`: Tab completion

- **file_completion:** all files, folders only (`cd`), and programs for a command typed as a path (`./run`).
- **escaping:** whatever characters a file's name has, what Tab types for it is read as that name.

## `scripts.rs`

Each test runs the real binary (mostly `prsh -c`, also script files, modules and `--check`) in a fresh folder, which is also `HOME`, and checks stdout, stderr and the exit code.

- **scripts_match_python:** about 40 scripts without a command (`$` and `@` in strings, comments and f-strings, decorators, arguments, stdin, tracebacks, syntax errors, warnings, exit codes, threads, exit handlers, closed outputs, a fork, signals) print the same, with the same errors and exit code, as with `python3`, started as a file, on stdin and with `-c`.
- **capture_and_statements:** a captured value loses its final newline, a command alone prints. A command in a list or a lambda, run order, methods on `$word`. Commands still run when Python's `sys.stdout` is closed or `None`.
- **python_values_in_commands:** `@name`, lists, tuples, sets, dicts, generators and ranges spread into arguments, but not `bytes`, a subclass of `str`, an enum's member (the enum itself does) or an object that has any attribute asked of it. `Path`, `@(expr)`, `x@(n)y`. An empty list gives no argument (alone, it is an empty command), a value never globs, a variable's neither, `None` is an error.
- **glued_list_is_an_error:** a list glued to text (`a@(x)`, quoted or not) or put in a variable (`${X} = [...]`) is refused.
- **no_word_splitting:** a value or a captured output with spaces stays one argument.
- **quoting:** single and double quotes, backslash, literal `$` and `@`, line continuation, a command over several lines with comments keeping line numbers.
- **forms_inside_a_word:** `@(...)`, `${NAME}` and `$(...)` anywhere in a word, quoted or not, several in a row, over two lines, in a file name and in a glob. `a$A`, `me@n.com`, `a~`, `~me`, `""~` and `a#b` are text. An unset or malformed `${NAME}` there is an error.
- **environment:** `${FOO}` read, set, `+=`, `None` unsets. Children see it. `${0}` and `${1}` are the script's arguments, read-only. `bytes` are set as they are. An unset variable in a command is an error, and `del` is refused.
- **globs_and_tilde:** `*`, `?`, `[ab]`, `**`, quoted globs are text, `@dir/*.txt`, `~`. A glob that matches nothing is an error. A folder that the user can't read isn't one, as in bash.
- **globs_keep_dot_slash:** `./*` gives `./-l`, not `-l`, which a command would read as an option.
- **double_star_stays_out_of_symlinks:** `**` doesn't go down through a link, one that leads out of the folder or back into it.
- **globs_match_as_in_bash:** 65 patterns give the same words in bash and prsh, in a folder with hidden files, links, spaces, a name starting with `-`, special characters, `é` (one character for `?`) and a name that isn't UTF-8. A `[` that nothing closes, or only after a `/`, is text.
- **random_commands_match_bash:** 400 random commands (quotes, globs, `~`, variables, comments, a redirection or a pipe) pass the same words, write the same files and succeed or fail as in bash. prsh may refuse one, never give it another meaning. They are the same ones each time: `SEED=2 cargo test random` tries others.
- **numbers_in_redirections:** `1>` and `1>>` are `>` and `>>`. `3>`, `12>`, `0<` and `2<` are errors, as are `1>&2`, `2>&2`, `2>&1x` and `2>&10`. `echo 1 > f` and `echo a1> f` write the digit.
- **pipes_and_redirections:** `|`, `>`, `>>`, `<`, `2>`, `2>>`, `2>&1`, `<<<` with a value, with a text that isn't a pattern (`2*3`), a big here-string, a slot as a file name, the order of `2>&1 > file`, `2>&1` alone, bytes. Two file names are an error.
- **a_long_text_for_a_background_command:** a background command gets a million bytes of `<<<` text, although it reads them after the script ended.
- **a_value_too_big_for_memory:** `x = $(cat /dev/zero)` raises `MemoryError` once memory is full, and ends `cat`.
- **reader_that_stops_early_is_not_a_failure:** when prsh's own reader is gone (`prsh s.prsh | head`), the command writing to it ends and the script goes on, as in bash.
- **a_reader_gone_stops_the_script:** the script itself ends at its next output, of SIGPIPE and without a message, whether it only prints or also runs commands. The error of a pipe of its own is shown.
- **ctrl_c_before_a_command:** a Ctrl-C that reaches only prsh, just before a command starts, ends that command too.
- **every_system_call:** `strace` sends a Ctrl-C at each system call that prsh makes for a script, from its start to its end, about 700. prsh ends quietly each time, having done what came before, and a pattern looks in no other folder. Then each call that can fail does, from the script's opening on, one at a time (too many open files, no memory, a read error...): the output is the same, or prsh says what failed and doesn't exit with 0.
- **a_slow_folder_stops_no_other_thread:** Python's other threads go on while a pattern reads a folder that takes a second.
- **ctrl_c_with_a_slow_reader:** Ctrl-C, or the script's own handler of another signal, stops a script whose output waits for a reader that doesn't read.
- **a_reader_of_messages_gone:** when nothing reads stderr, `-x`, `exit('bye')`, `--check` and a bad option change nothing else: same output, same exit code.
- **ctrl_c_while_a_named_pipe_opens:** Ctrl-C stops `$(cat < pipe)` when nothing writes to the pipe.
- **commands_get_default_signals:** children have no blocked or ignored signals.
- **an_ignored_sigchld_is_not_inherited:** prsh started with SIGCHLD ignored still gets exit statuses.
- **long_failed_commands:** a long command in an error message has its quotes and is cut on a character boundary.
- **background_commands_are_collected:** finished background commands leave no zombies.
- **success_as_a_bool:** `$?` gives `True` or `False`, also for `cd`. A command that can't start still raises (127, 1). Ctrl-C raises `KeyboardInterrupt`.
- **background_jobs:** `$(cmd &)` gives a job: `running`, `pid`, its `repr`, `wait()` twice raising the status kept after it was collected. A pipeline's pid is its last command's. `kill()` of a pipeline and of a stopped job (143). Ctrl-C stops `wait()` but not the job. Several jobs at once.
- **streams:** `$(cmd |)`: lines as they come, without `\n` or `\r\n`, blank lines and a last line without `\n` kept, bytes that aren't UTF-8, an empty stdin unless redirected, starting at once, a failure after the last line (pipefail too), every command of the pipeline ended and waited for after `break` or when the value goes away, one that ignores SIGTERM ending at its next write, Ctrl-C (also during the final wait, after which the next call still raises its failure), a Ctrl-C at the end of a script exiting with 130, the errors (alone on its line, a builtin, not found) and `-x`.
- **failures_are_exceptions:** `ShellError` with `code`, `cmd` and `out` (the partial output). Pipefail, not found (127), not executable (126), killed by a signal (137), too many bytes of arguments (126), a redirection that fails, `cd`, each with the system's words, without Rust's "(os error 2)".
- **exit_codes:** an uncaught `ShellError` exits with its code. `suppress`, Unicode. Ctrl-C exits with 130 and prints nothing, a caught `KeyboardInterrupt` goes on.
- **a_custom_excepthook:** `sys.excepthook` shows an uncaught error in place of the traceback, and the exit code stays the error's.
- **open_files_are_written_at_exit:** a file left open gets what was written to it, at the end, after `exit(3)` and after an error.
- **a_full_disk_is_an_error:** `print` to `/dev/full` says so and exits with 120, as Python does.
- **a_reader_gone_at_exit:** output whose reader is gone (`prsh s.prsh | head`) isn't an error.
- **an_open_stream_ends_with_the_script:** a `$(cmd |)` still open at the end is ended.
- **a_script_without_an_interpreter_line_runs:** a script without `#!` runs with `sh`, alone and in a pipeline.
- **a_missing_interpreter:** a script whose `#!` names a missing program exits with 126 and says so, not "command not found".
- **a_quote_in_an_fstring_format:** `f"{5:'>4}"` and `f"{d:%b'%y}"`, also as a format inside another, open no string, so the commands after them work.
- **syntax_errors_show_the_users_line:** `;`, `&&`, `||`, `<<`, `$ ls`, `$()`, `$?` with `&`, a space or inside a command, a nested `&`, an unclosed quote, a `(`, a redirection without a file, also before a comment, `${}`, Python errors, f-strings, `$(echo hi)print(1)`, each with the user's line and where the error is in it.
- **tracebacks_show_the_users_line_unmarked:** the lines are the user's, also with `-c`. No `^^^` under a translated line, kept under the others.
- **cd_imports_nothing_from_the_folder:** `cd` runs no Python module of the folder it goes to (`pathlib.py`, `os.py`).
- **cd_and_jobs:** `cd` sets `PWD` and `OLDPWD`, `cd -`, `cd` alone goes home. Builtins can't be in a pipeline (first or last), be redirected or run with `&`. Two folders, and `cd -` without `OLDPWD`, are errors. `jobs` is an error in a script, which never prints `[1] pid`.
- **script_files_stdin_and_imports:** importing a `.py`, `__name__`, `__file__`, `${1}`, a script on stdin whose commands read the rest of stdin, `-` arguments, `--help`, `--version`. Bad options exit 2 (`-y`, `-xy`, `-c` alone, `-i` without a terminal, `--check` without files, a missing file).
- **a_link_to_a_script:** a script started through a link imports the modules next to the script itself. `__file__` and `${0}` are the link's.
- **scripts_that_are_not_text:** a file that isn't UTF-8 is refused (2), as is one on stdin (1) and one with a null byte. A comment that Python would take for the name of an encoding (`# Video encoding: h264`) changes nothing.
- **files_from_windows:** a script and a module with a byte order mark and `\r\n` line ends mean the same as without: continued lines, a quote over two lines, a comment, the line of an error.
- **trace:** what `-x` prints, how options combine, `--no-completions`, its order with Python's buffered output, nothing without `-x`.
- **prsh_modules:** `import` finds `name.prsh` after `name.py`, tracebacks and syntax errors name its lines, no `__pycache__` for it.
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
- **stdin_of_a_background_command:** a background command has an empty stdin, so it doesn't read the script's.
- **pwd_at_the_start:** `${PWD}` is the current folder when the environment has none, or another.
- **a_message_at_the_exit:** `exit("message")` comes after what was written to `sys.stderr` before it.
- **a_lambda_in_a_lambda:** the `:` of a lambda in another one's parameters doesn't start a block.
- **a_folder_that_is_not_utf8:** a script in such a folder has its right `__file__`, and imports the modules next to it.
- **a_line_too_big_for_memory:** a stream's line that never ends is an error, as such a value is.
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

Each test starts prsh in a pseudo-terminal, in a fresh folder that is also `HOME`, types keys and waits for what a user would see (escape sequences stripped, or kept for colors). The harness answers the line editor's cursor position requests as a terminal does, and types only once the line editor reads, so the tests also pass on a slow machine.

- **everyday_session:** a captured value shows at the prompt. Blocks indent by themselves and an empty line runs them. A complete line runs on the first Enter wherever the cursor is, an unfinished one gets a new line after the cursor's. Captured commands keep the terminal as stdin. `~/.prshrc` is read. Output without a final newline shows before the prompt. A failing command shows its error, which `pdb.pm()` then finds, and the shell goes on. Ctrl-C drops a half-typed line. Lines typed faster than they run are all kept. A folder's name can't send escape sequences. `exit(3)` exits with 3, and `~/.prsh_history` is private (0600).
- **ctrl_c_and_ctrl_z:** Ctrl-C stops a command, Ctrl-Z stops it, and `jobs`, `fg` resume it. Ctrl-Z and Ctrl-\\ don't stop the shell while it runs Python. Programs get default signals. A stopped pipeline whose first command failed still fails once resumed. A job stopped again keeps its number, and a wrong number is an error. A background job says when it's done, also when its line went on, or how it failed. `$?(...)` shows its value. It ignores Ctrl-Z, and so does a captured value. A job shows as `[1] pid` and can be waited for after it's reported done. Its `kill()` also ends what its commands started. A prsh whose output is captured reads a script from the terminal.
- **a_value_without_a_thread:** `x = $(cmd)` works with too little memory left to start a thread.
- **a_failed_start_does_not_wait:** `$(sleep 15 | nosuch &)` and the same with `|` fail at once, without waiting for `sleep`.
- **ctrl_z_stops_the_line:** after Ctrl-Z the rest of the line doesn't run, and `fg` still resumes the command. Code that catches the stop prints after its message. `bg` resumes the command in the background.
- **started_in_the_background:** a background command has an empty stdin. `$(prsh < /dev/tty &)` waits for `fg` before it takes the terminal.
- **the_terminal_goes_back:** after prsh, the `sh` that started it still reads the terminal. A process that prsh forked (`os.fork()`) doesn't give it back as it ends.
- **ctrl_d_with_a_job:** the first Ctrl-D warns when a job is left, stopped or running, a second one right after leaves. A command in between starts over.
- **no_controlling_terminal:** `setsid prsh` starts and runs commands, without job control.
- **the_terminal_is_gone:** once its terminal is closed, prsh ends without a signal that says so (SIGHUP ignored, or not sent since it isn't the controlling terminal): at its prompt, while it waits to know where the cursor is, and in the background.
- **prsh_imports_nothing_from_the_current_folder:** the shell's own imports (for a syntax error, a traceback) never run a module of the current folder. The user's `import` does.
- **completing_a_folder_named_tilde:** Tab on a folder named `~` gives `./~/`, not the home directory.
- **completion:** commands, prsh's own too, then files, a space after a single candidate, the shared prefix of several. Escaping, a name's control characters shown as `?`, folders ending with `/`, a line that a `\` continues, the menu not moving the line, Tab, arrows and Enter in the menu, quotes and `~`. Only programs and folders for a command typed as a path. Nothing in a string, a comment, a missing folder, for an unknown name or after a call. Python names and attributes, those that start with `_` only once it is typed. `@name` in a command, also as the command, and a bare `@` listing the session's own names.
- **editing_keys:** Ctrl-A, Ctrl-E, Home, End, arrows, Ctrl-W, Alt-Backspace, Ctrl-U, Ctrl-K, Ctrl-D, Delete, Ctrl-Y, Alt-B, Alt-F, Ctrl-Left, Ctrl-Right, Up, Ctrl-L.
- **last_word:** Alt-. puts the last command's last word at the cursor. Pressed again, the one of the command before takes its place, skipping Python lines, and past the oldest it stays. A changed line starts again from the newest command, the session's, even with the cursor back in the same place. In shell mode, inside the `$()`.
- **reverse_search:** Ctrl-R, Enter takes the match into the line and the next Enter runs it. Ctrl-R again goes to older matches, skipping duplicates. A failed search recovers with Backspace. Ctrl-G gives back the line typed before the search. A block comes back with its lines. The session's lines are searched too. Up and Down walk the history, Ctrl-C drops the line.
- **blocks_and_paste:** indentation follows the block, Backspace leaves a nested one, an open bracket continues the line. A paste is inserted as typed, without extra indentation, and each of its lines shows its value. A syntax error in a paste stops all of it and names its line.
- **interactive_after_a_script:** `-i` runs the script, then the shell, even after Ctrl-C, with the script's names and arguments and without `~/.prshrc`. `-x` goes on. The script's background command is collected. The shell's exit code is the last command's.
- **program_completions:** completion files, with fake ones. A file gets the words up to the cursor, and its candidates are filtered, sorted, deduplicated and escaped (the list shows them as they are), with no space after `=` or `:`. Its commands leave the terminal as it was, read nothing from it and print no errors on it. Redirections are left out of the words. `~/.config` comes before each absolute folder of `XDG_DATA_DIRS`, and a relative one is ignored. `XDG_CONFIG_HOME` takes the place of `~/.config`. An error shows its traceback once, then files are completed. Ctrl-C stops a slow command or loop without a traceback and isn't left pending, and a load stopped that way is tried again. Ctrl-\\ doesn't kill. `prsh_complete`, also without words (every command), for a program's path and for a command inside another, and its recursion ending in one `RecursionError`. prsh's own commands (`cd`, `fg`, `bg`, `prsh`). `--no-completions`.
- **example_completions:** the example files that serve many programs (ls, docker, terraform, ansible, flask, sops, ping, python for pydoc), each copied under the name of a fake program that answers as the real ones do (`--help`, cobra, `complete -C`, argcomplete, click, urfave/cli) and checks how it was asked.
- **ctrl_z_in_a_completion:** Ctrl-Z during a completion file's command doesn't stop it, which would hang the shell. Checked in a prsh started from prsh, since the kernel drops Ctrl-Z for a terminal's first shell.
- **exit_in_prshrc:** `exit()` in `~/.prshrc` runs the exit handlers and shows what was printed.
- **no_home:** without `HOME`, or with a relative one, no `.prshrc` and a history in memory only, never the current folder's.
- **terminal_marks:** what the terminal is told: where the prompt starts, where a command's output starts and ends (OSC 133), the host and the folder (OSC 7, with a space in its name) and the title.
- **files_that_cannot_be_read:** with a `.prshrc` or a history file that isn't UTF-8, or a read-only history, the shell says so and starts. Up finds the old commands when they can be read, and the session's.
- **terminal_settings:** what `stty` changes stays, also from `~/.prshrc`, but not what a command that failed changed.
- **ls_colors_changes:** a change to `LS_COLORS` shows at the next Tab.
- **enter_in_shell_mode:** in an open quote, `@(` or `$(`, or after a `\`, Enter breaks the line at the cursor, before the `)`.
- **shell_mode:** Ctrl-X switches a line into and out of `$()` (the red dot, the cursor kept, which lines count as one command). Each new line starts as `$()` with Tab working inside, after Ctrl-C too. `$()` alone is an error. Up recalls a Python line as Python. Ctrl-X during Ctrl-R, and Ctrl-X or Ctrl-G with the completion menu open. Inside a block, keeping the indentation and the cursor's place. Ctrl-D and Ctrl-U on `$()`.
- **streams:** `$(cmd |)` at the prompt: lines as they come, an empty stdin, what a command prints as it ends shown before the prompt, Ctrl-C ending it and what it started, Ctrl-C during the wait for one that ignores SIGTERM, one that asks on the terminal failing at once, nothing in `jobs` or for `fg` and no job message afterwards, `cmd |` alone in shell mode an error.
- **tutor:** `examples/tutor.prsh` at the prompt: each lesson's answer typed in turn, a wrong one leaving the lesson as it is, the usual prompt after the last, its folder deleted at the exit.
- **custom_prompt:** `sys.ps1` and `sys.ps2`, a failing prompt (its traceback, then the default), Ctrl-C while a slow prompt is computed, the menu with a prompt without a trailing space, the red dot of shell mode in a custom prompt.
- **a_final_backslash:** a Python line that ends with `\` goes on with the next one.
- **a_command_in_a_thread:** a thread's command leaves the terminal to the line editor, and has no input. Commands of a pool of threads end on Ctrl-C, and Ctrl-Z does nothing to them. Checked in a prsh started from prsh, where the kernel doesn't drop Ctrl-Z.
- **ctrl_c_with_a_process_left_behind:** the same as in `scripts.rs`, at the prompt.
- **one_warning:** Python's warning about a typed line comes once.
- **enter_after_an_indented_line:** a command or a list over several lines runs at the first Enter, also when its last line is indented.
- **a_terminal_left_non_blocking:** after a program that leaves the terminal non-blocking, a long output is written whole and the shell goes on.
- **a_block_typed_ahead:** a block typed while a command runs is taken as at the prompt.
- **alt_dot_and_unfinished_commands:** Alt-. passes over the commands of the history that aren't whole.
- **a_block_that_is_an_error_so_far:** in a block typed line by line, a line that is an error so far (`nonlocal count` before `count` is set) doesn't end it.
- **commands_of_a_forked_worker:** the commands of a `multiprocessing` worker leave the terminal to the shell.
- **a_paste_that_ends_with_a_colon:** Enter after a paste of several statements that ends with `for ...:` adds a line.
- **started_in_an_orphaned_group:** prsh ends when it is in the background and nothing can bring it back, rather than ask for the terminal forever.
- **jobs_says_what_is_stopped:** `$jobs` shows `stopped` for a pipeline stopped by Ctrl-Z and for a background command that reads the terminal, and `running` after `bg`.
- **typing_exit:** `exit 5` in shell mode leaves with status 5.

## Not tested

- The VS Code grammar in `editors/vscode/`.
- Speed: the Performance section of the README is measured by hand.
