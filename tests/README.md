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
- **statement_or_value:** a command alone on its line runs (output to the terminal), one whose value is used is captured: after `=`, in a list, after a lambda's `:` (which isn't a block's), with `;`, with a method call.
- **success_as_a_bool:** `$?(...)` and `$?word` give the status mode, as a statement or a value. Inside a command `$?` is an error, except in quotes.
- **env_vars:** `${NAME}` becomes an item of `__prsh_env__`, also with `+=`. `${1A}` is an error.
- **slots_and_nesting:** `@name`, `@(expr)` and nested `$(...)` become the call's arguments in order, also inside double quotes. `user@host` and `'a@b'` are text.
- **lines_are_kept:** a command over several lines keeps every following line on its line number.
- **error_columns_count_characters:** columns count characters, not bytes, in non-ASCII text.
- **errors:** `;`, `&&` and `$ ls` are errors. An unclosed `$(`, quote or triple quote is unfinished, so the prompt continues the line.
- **pipeline_structure:** the words and redirections the parser makes of a pipeline: a glob kept as text for later, `${NAME}` and `@(...)` inside double quotes (where `@name` is text), an escaped space, `nix#x`, a comment.

### `src/complete.rs`: Tab completion

- **file_completion:** all files, folders only (`cd`), and programs for a command typed as a path (`./run`).
- **completion_context:** what the cursor is on (a command name, an argument with the command's earlier words, a redirection's file, a Python name, `@name`), through quotes, `$(...)`, `$?(...)`, `@(...)` and pipes. A redirection and its file aren't the command's words.
- **last_words:** the last word of a history entry for Alt-., as written (quotes, `@(...)`, `$(...)`), after a pipe, after `;` (the last command's), a redirection's file, never a trailing `&` or `|` nor the `&1` of `2>&1`. A line that doesn't start with a command (`x = $(ls)`) or doesn't end with one (`$ls.splitlines()`) has none.
- **quoting:** escaping a file name and unquoting a typed word give back the same text.
- **prsh_options_are_in_its_usage:** prsh's options for Tab are those of `prsh --help`.

## `scripts.rs`

Each test runs the real binary (mostly `prsh -c`, also script files, modules and `--check`) in a fresh folder, which is also `HOME`, and checks stdout, stderr and the exit code.

- **plain_python_runs_unchanged:** Python with decorators, `@` as matmul, f-strings, and `$` or `@` in strings and comments.
- **capture_and_statements:** a captured value loses its final newline, a command alone prints. A command in a list or a lambda, run order, methods on `$word`.
- **python_values_in_commands:** `@name`, lists and tuples spread into arguments, `Path`, `@(expr)`, `x@(n)y`. An empty list gives no argument, values never glob, `None` is an error.
- **glued_list_is_an_error:** a list glued to text (`"a@(x)"`) is refused.
- **no_word_splitting:** a value or a captured output with spaces stays one argument.
- **quoting:** single and double quotes, backslash, literal `$` and `@`, `ssh@host`, `nix#pkg`, line continuation, a command over several lines with comments keeping line numbers.
- **environment:** `${FOO}` read, set, `+=`, `None` unsets. Children see it. `${0}` and `${1}` are the script's arguments, read-only. An unset variable in a command is an error, and `del` is refused.
- **globs_and_tilde:** `*`, `?`, `[ab]`, `**`, quoted globs are text, `@dir/*.txt`, `~`. A glob that matches nothing is an error.
- **pipes_and_redirections:** `|`, `>`, `>>`, `<`, `2>`, `2>>`, `2>&1`, `<<<` with a value, a big here-string, a slot as a file name, the order of `2>&1 > file`, bytes.
- **reader_that_stops_early_is_not_a_failure:** when prsh's own reader is gone (`prsh s.prsh | head`), the command writing to it ends and the script goes on, as in bash.
- **commands_get_default_signals:** children have no blocked or ignored signals.
- **an_ignored_sigchld_is_not_inherited:** prsh started with SIGCHLD ignored still gets exit statuses.
- **long_failed_commands:** a long command in an error message is cut on a character boundary.
- **background_commands_are_collected:** finished background commands leave no zombies.
- **success_as_a_bool:** `$?` gives `True` or `False`, also for `cd`. A command that can't start still raises (127, 1). Ctrl-C raises `KeyboardInterrupt`.
- **background_jobs:** `$(cmd &)` gives a job: `running`, `pid`, its `repr`, `wait()` twice raising the status kept after it was collected. A pipeline's pid is its last command's. `kill()` of a pipeline and of a stopped job (143). Ctrl-C stops `wait()` but not the job. Several jobs at once.
- **streams:** `$(cmd |)`: lines as they come, without `\n` or `\r\n`, blank lines and a last line without `\n` kept, bytes that aren't UTF-8, an empty stdin unless redirected, starting at once, a failure after the last line (pipefail too), every command of the pipeline ended and waited for after `break` or when the value goes away, one that ignores SIGTERM ending at its next write, Ctrl-C (also during the final wait, after which the next call still raises its failure), a Ctrl-C at the end of a script exiting with 130, the errors (alone on its line, a builtin, not found) and `-x`.
- **failures_are_exceptions:** `ShellError` with `code`, `cmd` and `out` (the partial output). Pipefail, not found (127), not executable (126), killed by a signal (137), a redirection that fails, `cd`.
- **exit_codes:** an uncaught `ShellError` exits with its code, a Python error with 1. `suppress`, `cd`, a missing input file, Unicode, `sys.exit`, `exit('bye')`, `exit()`. Ctrl-C exits with 130 and prints nothing, a caught `KeyboardInterrupt` goes on.
- **syntax_errors_show_the_users_line:** `;`, `&&`, `||`, `<<`, `$ ls`, `$()`, `$?` with `&`, a space or inside a command, a nested `&`, an unclosed quote, `${}`, Python errors, f-strings, `$(echo hi)print(1)`, each with the user's line and a caret.
- **tracebacks_show_the_users_line_unmarked:** no `^^^` under a translated line, kept under the others.
- **cd_and_jobs:** `cd` sets `PWD` and `OLDPWD`, `cd -`, `cd` alone goes home. Builtins can't be in a pipeline or run with `&`. `jobs` is an error in a script, which never prints `[1] pid`.
- **script_files_stdin_and_imports:** importing a `.py`, `__name__`, `__file__`, `${1}`, a script on stdin whose commands read the rest of stdin, `-` arguments, `--help`, `--version`. Bad options exit 2 (`-y`, `-xy`, `-c` alone, `-i` without a terminal, `--check` without files, a missing file).
- **trace:** what `-x` prints, how options combine, `--no-completions`, its order with Python's buffered output, nothing without `-x`.
- **prsh_modules:** `import` finds `name.prsh` after `name.py`, tracebacks and syntax errors name its lines, no `__pycache__` for it.
- **check_and_translate:** `--check` runs nothing and reports prsh and Python errors with file and line. `--translate` prints the Python. `--check` alone exits 2.
- **translate_into_a_closed_pipe:** `--translate` whose reader is gone stops quietly, with status 0.
- **examples_are_valid:** `--check` on every file of `examples/`.
- **tutor_needs_the_interactive_shell:** `examples/tutor.prsh` run without `-i` says how to start it, and deletes its folder.
- **completion_links_are_listed:** the shared completion files listed in `examples/README.md` are the symlinks in `examples/completions`.
- **bytes_that_are_not_utf8_survive:** captured output that isn't UTF-8 goes back into a command unchanged.
- **nesting:** `$(...)` inside `@(...)` inside `$(...)`, at several levels.

## `interactive.rs`

Each test starts prsh in a pseudo-terminal, in a fresh folder that is also `HOME`, types keys and waits for what a user would see (escape sequences stripped, or kept for colors). The harness answers the line editor's cursor position requests as a terminal does, and types only once the line editor reads, so the tests also pass on a slow machine.

- **everyday_session:** a captured value shows at the prompt. Blocks indent by themselves and an empty line runs them. A complete line runs on the first Enter wherever the cursor is, an unfinished one gets a new line after the cursor's. Captured commands keep the terminal as stdin. `~/.prshrc` is read. Output without a final newline shows before the prompt. A failing command shows its error and the shell goes on. Ctrl-C drops a half-typed line. Lines typed faster than they run are all kept. A folder's name can't send escape sequences. `exit(3)` exits with 3, and `~/.prsh_history` is private (0600).
- **ctrl_c_and_ctrl_z:** Ctrl-C stops a command, Ctrl-Z stops it, and `jobs`, `fg` resume it. Ctrl-Z and Ctrl-\\ don't stop the shell while it runs Python. Programs get default signals. A stopped pipeline whose first command failed still fails once resumed. A job stopped again keeps its number. A background job says when it's done. `$?(...)` shows its value and ignores Ctrl-Z. A job shows as `[1] pid` and can be waited for after it's reported done. A prsh whose output is captured reads a script from the terminal.
- **completion:** commands, then files, a space after a single candidate, the shared prefix of several. Escaping, folders ending with `/`, the menu not moving the line, Tab, arrows and Enter in the menu, quotes and `~`. Python names and attributes. `@name` in a command, also as the command, and a bare `@` listing the session's own names.
- **editing_keys:** Ctrl-A, Ctrl-E, Home, End, arrows, Ctrl-W, Alt-Backspace, Ctrl-U, Ctrl-K, Ctrl-D, Delete, Ctrl-Y, Alt-B, Alt-F, Ctrl-Left, Ctrl-Right, Up, Ctrl-L.
- **last_word:** Alt-. puts the last command's last word at the cursor. Pressed again, the one of the command before takes its place, skipping Python lines, and past the oldest it stays. A changed line starts again from the newest command, the session's, even with the cursor back in the same place. In shell mode, inside the `$()`.
- **reverse_search:** Ctrl-R, Enter takes the match into the line and the next Enter runs it. Ctrl-R again goes to older matches, skipping duplicates. A failed search recovers with Backspace. Ctrl-G gives back the line typed before the search. A block comes back with its lines. The session's lines are searched too. Up and Down walk the history, Ctrl-C drops the line.
- **blocks_and_paste:** indentation follows the block, Backspace leaves a nested one, an open bracket continues the line. A paste is inserted as typed, without extra indentation, and each of its lines shows its value. A syntax error in a paste stops all of it and names its line.
- **interactive_after_a_script:** `-i` runs the script, then the shell, even after Ctrl-C, with the script's names and arguments and without `~/.prshrc`. `-x` goes on. The script's background command is collected. The shell's exit code is the last command's.
- **program_completions:** completion files, with fake ones. A file gets the words up to the cursor, and its candidates are filtered, sorted, deduplicated and escaped, with no space after `=` or `:`. Its commands leave the terminal as it was, read nothing from it and print no errors on it. Redirections are left out of the words. `~/.config` comes before each absolute folder of `XDG_DATA_DIRS`, and a relative one is ignored. An error shows its traceback once, then files are completed. Ctrl-C stops a slow command or loop without a traceback and isn't left pending, and a load stopped that way is tried again. Ctrl-\\ doesn't kill. `prsh_complete`, and its recursion ending in one `RecursionError`. prsh's own commands (`cd`, `fg`, `bg`, `prsh`). `--no-completions`.
- **example_completions:** the example files that serve many programs (ls, docker, terraform, ansible, flask, sops, ping, python for pydoc), each copied under the name of a fake program that answers as the real ones do (`--help`, cobra, `complete -C`, argcomplete, click, urfave/cli) and checks how it was asked.
- **ctrl_z_in_a_completion:** Ctrl-Z during a completion file's command doesn't stop it, which would hang the shell. Checked in a prsh started from prsh, since the kernel drops Ctrl-Z for a terminal's first shell.
- **exit_in_prshrc:** `exit()` in `~/.prshrc` runs the exit handlers and shows what was printed.
- **no_home:** without `HOME`, or with a relative one, no `.prshrc` and a history in memory only, never the current folder's.
- **ls_colors_changes:** a change to `LS_COLORS` shows at the next Tab.
- **shell_mode:** Ctrl-X switches a line into and out of `$()` (the red dot, the cursor kept, which lines count as one command). Each new line starts as `$()` with Tab working inside, after Ctrl-C too. `$()` alone is an error. Up recalls a Python line as Python. Ctrl-X during Ctrl-R, and Ctrl-X or Ctrl-G with the completion menu open. Inside a block, keeping the indentation. Ctrl-D and Ctrl-U on `$()`.
- **streams:** `$(cmd |)` at the prompt: lines as they come, an empty stdin, what a command prints as it ends shown before the prompt, Ctrl-C ending it and what it started, Ctrl-C during the wait for one that ignores SIGTERM, one that asks on the terminal failing at once, nothing in `jobs` and no job message afterwards, `cmd |` alone in shell mode an error.
- **tutor:** `examples/tutor.prsh` at the prompt: each lesson's answer typed in turn, a wrong one leaving the lesson as it is, the usual prompt after the last, its folder deleted at the exit.
- **custom_prompt:** `sys.ps1` and `sys.ps2`, a failing prompt (its traceback, then the default), Ctrl-C while a slow prompt is computed, the menu with a prompt without a trailing space, the red dot of shell mode in a custom prompt.

## Not tested

- The terminal marks (OSC 7 for the folder, OSC 133 for prompts and commands) and the window title.
- The VS Code grammar in `editors/vscode/`.
- Speed: the Performance section of the README is measured by hand.
