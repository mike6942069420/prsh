use crate::types::*;
use std::io::Write;
use std::process::Command;
use pyo3::prelude::*;
use pyo3::types::PyDict;
use std::ffi::CString;

pub struct PythonState {
    globals: Py<PyDict>,
}

pub fn exec_buffer(stdout: &mut impl Write, buffer: &String, mode: &CommandType, python_state: &PythonState) {
    let buffer = buffer.trim();
    if buffer.is_empty() {
        return;
    }

    if buffer == "exit" {
        std::process::exit(0);
    }

    if buffer == "clear" {
        write!(stdout, "{}", termion::clear::All).unwrap();
        return;
    }

    match mode {
        CommandType::Shell => {

            let mut parts = buffer.split_whitespace();
            let command = match parts.next() {
                Some(cmd) => cmd,
                None => return,
            };
            let args: Vec<&str> = parts.collect();

            let status = std::process::Command::new(command)
                .args(&args)
                .status();

            match status {
                Ok(s) => {
                    if !s.success() {
                        writeln!(stdout, "Command exited with {}", s).unwrap();
                    }
                }
                Err(e) => {
                    writeln!(stdout, "Failed to execute '{}': {}", command, e).unwrap();
                }
            }
        }
        CommandType::Python => {
            // python execution of the line
            Python::attach(|py| {
                let globals = python_state.globals.bind(py);
                let code = CString::new(buffer).unwrap();
                match py.run(&code, Some(&globals), None) {
                    Ok(_) => {}
                    Err(e) => {
                        writeln!(stdout, "Python error: {}", e).unwrap();
                    }
                }
            });
        }
    }
}

pub fn init_python() -> PyResult<PythonState> {
    Python::attach(|py| {
        let globals = PyDict::new(py);

        // Provide builtins
        globals.set_item("__builtins__", py.import("builtins")?)?;

        // Optional: preload useful modules

        let code = CString::new("import os, sys, subprocess").unwrap();
        py.run(&code, Some(&globals), None)?;

        Ok(PythonState {
            globals: globals.into(),
        })
    })
}