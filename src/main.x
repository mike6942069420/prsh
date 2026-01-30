mod types;

use std::ffi::CString;
use pyo3::prelude::*;
use pyo3::types::PyDict;
use rustyline::{DefaultEditor, error::ReadlineError};
use types::*;



fn return_prompt(mode: &CommandType)-> String {
    let current_dir = std::env::current_dir().unwrap_or_default();
    let mut dir_name = current_dir.file_name().unwrap_or_default();
    if dir_name.is_empty() {
        dir_name = current_dir.as_os_str();
    }
    let user = std::env::var("USER").unwrap_or_default();
    format!("[{}:{}] {}> ", user, dir_name.to_string_lossy(), mode)
}

fn main() -> PyResult<()> {
    let mut rl = DefaultEditor::new().unwrap(); 
    let mut mode = CommandType::Shell;

    Python::attach(|py| {
        let locals = PyDict::new(py);

        loop {
            // 1. Print prompt
            // get only the last component of the current directory
            // 2. Read input
            let readline = rl.readline(&return_prompt(&mode));
            match readline {
                Ok(line) => {
                    rl.add_history_entry(line.as_str()).unwrap();

                    let input = line.trim().to_string();
                    if input.is_empty() {
                        mode = match mode {
                            CommandType::Python => CommandType::Shell,
                            CommandType::Shell => CommandType::Python,
                        };
                        continue;
                    }
                    if input == "exit" {
                        break;
                    }
                    if input.starts_with("cd") {
                        let path = input[3..].trim();
                        let result = std::env::set_current_dir(path);
                        if let Err(e) = result {
                            eprintln!("cd: {}", e);
                        }
                        continue;
                    }

                    // 

                    // --- Parsing logic ---
                    if input.starts_with('@') {
                        // Treat whole line as system command
                        // Replace $() and $var inside it
                        let python_command = transform_shell_to_python(&input, py, &locals);
                        exec_python(py, &python_command, &locals);
                    } else {
                        // Treat as Python
                        // Replace inline shell commands @(...) or @command with subprocess.run
                        let python_command = transform_python_shell(&input);
                        exec_python(py, &python_command, &locals);
                    }
                },
                Err(ReadlineError::Interrupted) => {
                    println!("CTRL-C");
                    break
                },
                Err(ReadlineError::Eof) => {
                    println!("CTRL-D");
                    break
                },
                Err(err) => {
                    println!("Error: {:?}", err);
                    break
                }
            };
        }
        Ok(())
    })
}

/// Converts a shell line into a Python subprocess.run call with f-string interpolation
fn transform_shell_to_python(shell_line: &str, py: Python, locals: &pyo3::Bound<'_, PyDict>) -> String {
    let mut command = shell_line.trim_start_matches('@').trim().to_string();

    // Replace all $(...) with f-string placeholders using Python evaluation
    let mut result = String::new();
    let mut rest = command.as_str();
    while let Some(start) = rest.find("$(") {
        let before = &rest[..start];
        result.push_str(before);
        let after_start = &rest[start + 2..];
        if let Some(end) = after_start.find(')') {
            let expr = &after_start[..end];
            // replace with {expr} in f-string
            result.push_str("{");
            result.push_str(expr);
            result.push_str("}");
            rest = &after_start[end + 1..];
        } else {
            // unmatched $(
            result.push_str("$(");
            rest = after_start;
        }
    }
    result.push_str(rest);

    // wrap in f-string subprocess.run
    format!(
        "import subprocess; subprocess.run(f\"{}\", shell=True, check=True)",
        result
    )
}

/// Converts inline Python shell commands into subprocess.run
/// Replaces:
/// - @(...) → subprocess.run(f"...")
/// - @command → subprocess.run(f"...")
fn transform_python_shell(py_line: &str) -> String {
    let mut line = py_line.to_string();

    // Replace @(...) blocks first
    let mut result = String::new();
    let mut rest = line.as_str();
    while let Some(start) = rest.find("@(") {
        result.push_str(&rest[..start]);
        let after_start = &rest[start + 2..];
        if let Some(end) = after_start.find(')') {
            let cmd = &after_start[..end];
            result.push_str(&format!(
                "subprocess.run(f\"{}\", shell=True, check=True)",
                cmd
            ));
            rest = &after_start[end + 1..];
        } else {
            // unmatched @(
            result.push_str("@(");
            rest = after_start;
        }
    }
    result.push_str(rest);

    // Replace single-word @command occurrences (space-delimited)
    // This handles: @mkdir Folder{i} → subprocess.run(f"mkdir Folder{i}", shell=True)
    let mut final_line = String::new();
    for token in result.split_whitespace() {
        if token.starts_with('@') && !token.starts_with("@(") {
            let cmd = token.trim_start_matches('@');
            final_line.push_str(&format!("subprocess.run(f\"{}\", shell=True, check=True) ", cmd));
        } else {
            final_line.push_str(token);
            final_line.push(' ');
        }
    }

    final_line.trim_end().to_string()
}

fn exec_python(py: Python, text: &str, locals: &pyo3::Bound<'_, PyDict>) {
    if let Ok(c_str) = CString::new(text) {
        match py.run(&c_str, None, Some(locals)) {
            Ok(_) => {}
            Err(e) => {
                e.print(py);
            }
        }
    } else {
        eprintln!("Failed to convert command to C string");
    }
}
