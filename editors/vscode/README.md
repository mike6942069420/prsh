# prsh

Syntax highlighting for prsh, a shell whose language is Python: shell commands are written with
`$`, everything else is plain Python.

```prsh
files = $(ls *.rs)
for f in files.splitlines():
    $(rustfmt @f)
if "main.rs" in files:
    $(cargo build --release 2>&1 | tail -n @(n + 1))
${EDITOR} = "vim"
```

## Highlighted
- **Files:** `.prsh`, `~/.prshrc`, and scripts that start with `#!/usr/bin/env prsh`.
- **Python**, with VS Code's own Python grammar.
- **Commands:** `$(...)` and `$word`, the command names, pipes, redirections, `&`, globs, `~` and
  quotes.
- **Python values in commands:** `@name` and `@(expr)`; inside double quotes, only `@(expr)`.
- **Environment variables:** `${NAME}`.
- **Errors:** `;`, `&&` and `||` inside a command, which prsh doesn't support.

## Not included
Error checking and completion: the Python extension doesn't analyse `.prsh` files. Run
`prsh --check` for syntax errors.
