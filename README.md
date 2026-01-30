# prsh

A Python language based shell written in Rust.
This is essentially a Rust wrapper around the Python interpreter to provide shell-like capabilities by combining shell commands and Python code.

## Motivation
This project stems from personal frustration with existing interactive shells:
- **Bash**: Quick, minimal and pretty much the reference shell which are features I like but the syntax feels horrible and I am too lazy to learn it properly.
- **Xonsh**: Python based shell which uses an actual proper programming language, however it is slow as an interactive shell and does a bit too much for my liking, here too I am too lazy to learn it properly.
- **Everything else**: never tried them, don't care to, I want an actual programming language for the shell.

So the idea is to have something simple and minimal like Bash but with Python as the main language for handling logic and flow control.

## Features
The shell has two modes of operation:
1. **Shell mode**: In this mode the shell behaves like a traditional shell, commands are treated as programs to be executed, pipes and redirections are supported.
2. **Python mode**: In this mode the shell behaves like a Python interpreter, commands are treated as Python code to be executed.

The operation mode is determined by the enveloping of the command:
- Commands enveloped in $(`multiple commands`) or $`single_command` are treated as shell commands.
- Commands enveloped in @(`multiple commands`) or @`single_command` are treated as Python code.

In the shell's interactive mode, you can omit the enveloping by pressing `Ctrl-t` to toggle between shell and Python modes as is denoted by the prompt (either `@>` for Python mode or `$>` for shell mode).

### Mixing shell commands and Python code
The syntax allows for mixing shell commands and Python code seamlessly, for example:
```python
@(my_var = $("ls -l | grep .rs"))  # assign all .rs files to a Python variable
@my_var                             # print the variable    
@(for file in my_var: print(file))  # iterate over the files
$(echo @my_var)                     # use the Python variable in a shell block
```
The initial `@` or `$` can be omitted in interactive mode by toggling the mode with `Ctrl-t`.

### Running scripts
You can also run scripts written in this mixed syntax by passing the script file as an argument to the shell:
```bash
prsh my_script.prsh
```
In the script file, you can use the same syntax for mixing shell commands and Python code as described above. To toggle default modes in a script file, the command `#mode shell` or `#mode python` can be used. For example:
```python
#mode shell
echo "This is shell mode"
@files = ls *.rs
#mode python
for file in files:
    print(file)
```
### Other syntax features
- Comments can be added using `#` for single line comments and `'''` or `"""` for multi-line comments, similar to Python.
- Standard Python syntax is supported in Python mode and pretty much any python code can be executed as the full python interpreter is available.
- Shell commands support standard piping `|` and redirections `>`, `<`, `>>` .
- All standard shell features (TO-SPECIFY) are supported.

## Implementation
The shell is fully written in Rust and uses the [pyo3](https://pyo3.rs/) crate to interface with the Python interpreter of the system.
The command line interaction is handled by the [rustyline](https://crates.io/crates/rustyline) crate which provides a readline-like experience and also by [termion](https://crates.io/crates/termion) for additional terminal capabilities.

### TODO
- [ ] Rewrite the cli experience
- [ ] Implement parsing of the mixed syntax
- [ ] Implement execution of shell commands and Python code
- [ ] Add script file support
- [ ] ...
  
## License
Good old GPLv3, all crates used (pyo3, rustyline, termion) are compatible with this license. See their source repositories for more information.