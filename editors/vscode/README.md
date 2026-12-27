# prsh

Syntax highlighting for [prsh](https://github.com/mike6942069420/prsh), a shell with Python as its
language. In prsh, commands start with `$` and everything else is plain Python. The extension
doesn't include prsh itself, which you install from its repository.

```prsh
files = $*(ls *.rs)
for f in files:
    $ rustfmt @f
if "main.rs" in files:
    $ cargo build --release 2>&1 | tail -n @(n + 1)
${EDITOR} = "vim"
```

## Highlighted
- **Files:** `.prsh`, `~/.prshrc`, and scripts that start with `#!/usr/bin/env prsh`.
- **Python**, with VS Code's own Python grammar.
- **Commands:** `$ ls -l`, `$(ls -l)` and `$ls`, and the same after a sign (`$*`, `$?`, `$!`, `$|`,
  `$&`), with their names, pipes, redirections, globs, `~` and quotes. Also in an f-string's `{}`.
- **Python values in commands:** `@name` and `@(expr)`, also in a word or in double quotes.
- **Environment variables:** `${NAME}`.
- **Errors:** what prsh doesn't support in a command (`;`, `&&`, `||`, `&`, and `>&` except in
  `2>&1`), and a `$` that starts none (`$./run.sh`).

## Not included
Error checking and completion: the Python extension doesn't analyse `.prsh` files. Run
`prsh --check` for syntax errors.

## Changelog
- **0.1.12** (2026-12-27): commands and `${NAME}` in an f-string's `{}`, as prsh 0.14 reads them.
- **0.1.11** (2026-12-27): commands as prsh 0.13 reads them: `$ ls -l` up to the end of the line, the
  signs `$*`, `$!`, `$|` and `$&`, and `@name` in a word or in double quotes.
- **0.1.10** (2026-12-25): `1>`, and `@(...)`, `${NAME}` and `$(...)` inside a word, as prsh 0.11
  reads them. `>&` marked as an error, except in `2>&1`.
- **0.1.9** (2026-12-21): `$?(...)` and `$?word`, as prsh 0.8 reads them, and `$?` inside a command
  marked as an error.
- **0.1.8** (2026-12-20): a shorter description, and an opening that says what prsh is.
- **0.1.7** (2026-12-16): a link to prsh at the top of this page.
- **0.1.6** (2026-12-16): links to the repository and its issues.
- **0.1.5** (2026-12-16): this changelog.
- **0.1.4** (2026-12-14): inside double quotes, only `@(expr)` is highlighted as a Python value,
  as prsh 0.3 reads it.
- **0.1.3** (2026-12-14): new publisher, `mike6942069420`.
- **0.1.2** (2026-12-13): an icon for `.prsh` files.
- **0.1.1** (2026-12-13): first version.
