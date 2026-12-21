//! The interactive shell: prompt, history, multi-line input, completion, terminal integration.

use crate::{Outcome, complete, exec, report, run, set_argv, syntax};
use pyo3::prelude::*;
use reedline::{
    Color, ColumnarMenu, EditCommand, Emacs, ExternalPrinter, FileBackedHistory, KeyCode,
    KeyModifiers, MenuBuilder, Prompt, PromptEditMode, PromptHistorySearch,
    PromptHistorySearchStatus, Reedline, ReedlineEvent, ReedlineMenu, SearchDirection, SearchQuery,
    Signal, default_emacs_keybindings,
};
use std::borrow::Cow;
use std::io::Write;
use std::ops::Range;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;

/// `rc`: sets `sys.argv` and runs `~/.prshrc` first; without it (`-i`), a script just did.
pub fn run(rc: bool) -> i32 {
    run::init_job_control();
    // Without a HOME, no `.prshrc` and a history in memory only: a relative path would be the
    // current folder's, which may come with what is being worked on.
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|h| h.is_absolute());
    Python::attach(|py| {
        run::flush_python(py); // what a script (`-i`) printed without a newline
        if !rc {
            return;
        }
        let _ = set_argv(py, vec!["prsh".into()], "");
        let Some(rc) = home.as_ref().map(|h| h.join(".prshrc")) else {
            return;
        };
        if let Ok(src) = std::fs::read_to_string(&rc)
            && let Err(e) = exec(py, &src, &rc.to_string_lossy(), false)
            && let Outcome::Exit(code) = report(py, e)
        {
            crate::exit(Some(code));
        }
    });

    let history = match &home {
        Some(home) => {
            // Created readable only by the user, like bash's: commands can hold secrets.
            let file = home.join(".prsh_history");
            let _ = std::fs::OpenOptions::new()
                .append(true)
                .create(true)
                .mode(0o600)
                .open(&file);
            FileBackedHistory::with_file(10_000, file)
        }
        None => FileBackedHistory::new(10_000),
    };
    let history = match history {
        Ok(h) => h,
        Err(e) => {
            eprintln!("prsh: {e}");
            return 1;
        }
    };
    let mut keys = default_emacs_keybindings();
    // Tab completes afresh each time (closing the open menu first); only arrows move in the menu.
    keys.add_binding(
        KeyModifiers::NONE,
        KeyCode::Tab,
        ReedlineEvent::Multiple(vec![
            ReedlineEvent::Esc,
            ReedlineEvent::Menu("completion".into()),
        ]),
    );
    // Enter goes to `enter`, unless it takes a completion, or a Ctrl-R match: during the search
    // `HistoryHintComplete` takes the match, and elsewhere it does nothing, as there are no hints.
    keys.add_binding(
        KeyModifiers::NONE,
        KeyCode::Enter,
        ReedlineEvent::UntilFound(vec![
            ReedlineEvent::MenuAccept,
            ReedlineEvent::HistoryHintComplete,
            ReedlineEvent::ExecuteHostCommand(String::new()),
        ]),
    );
    // Ctrl-X switches shell mode and Alt-. puts in a last word, closing the menu, or leaving
    // Ctrl-R as Esc does.
    for (modifier, key, command) in [
        (KeyModifiers::CONTROL, 'x', "mode"),
        (KeyModifiers::ALT, '.', "word"),
    ] {
        keys.add_binding(
            modifier,
            KeyCode::Char(key),
            ReedlineEvent::Multiple(vec![
                ReedlineEvent::Esc,
                ReedlineEvent::ExecuteHostCommand(command.into()),
            ]),
        );
    }
    // Errors of completion files are printed above the line being edited. They are sent while a
    // key is handled, and reedline prints them right after it, so it needn't wake up to look.
    let errors = ExternalPrinter::default();
    let _ = complete::ERRORS.set(errors.sender());
    let mut rl = Reedline::create()
        .use_bracketed_paste(true)
        .with_history(Box::new(history))
        .with_external_printer(errors)
        .with_poll_interval(std::time::Duration::from_secs(3600))
        .with_completer(Box::new(complete::Shell))
        .with_quick_completions(true)
        .with_partial_completions(true)
        .with_menu(ReedlineMenu::EngineCompleter(Box::new(
            ColumnarMenu::default()
                .with_name("completion")
                .with_text_style(Default::default()) // plain, or the file's color
                .with_match_text_style(Default::default())
                .with_marker(""), // in place of the prompt indicator (none), so the line stays put
        )))
        .with_edit_mode(Box::new(Emacs::new(keys)));
    let user = std::env::var("USER").unwrap_or_default();
    let mut host = [0u8; 256];
    unsafe { libc::gethostname(host.as_mut_ptr().cast(), host.len()) };
    let host = String::from_utf8_lossy(&host[..host.iter().position(|&c| c == 0).unwrap_or(0)])
        .into_owned();

    let mut shell = true;
    loop {
        run::reap_jobs(true);
        let dir = short_dir();
        let (ps1, ps2) = Python::attach(|py| (python_prompt(py, "ps1"), python_prompt(py, "ps2")));
        let mut prompt = ShellPrompt {
            ps1: ps1.unwrap_or_else(|| format!("\x1b[92m[{user}@{host}:{dir}]@\x1b[0m ")),
            ps2: ps2.unwrap_or_default(),
            shell,
        };
        terminal_marks(&host, &dir);
        rl = switch_line(rl, shell); // in shell mode, the line starts as `$()`, the cursor inside
        let mut word = None;
        let signal = loop {
            match rl.read_line(&prompt) {
                Ok(Signal::HostCommand(c)) if c == "mode" => {
                    shell = !shell;
                    prompt.shell = shell;
                    rl = switch_line(rl, shell);
                }
                Ok(Signal::HostCommand(c)) if c == "word" => word = last_word(&mut rl, word),
                Ok(Signal::HostCommand(_)) => rl = enter(rl),
                other => break other,
            }
        };
        rl = rl.with_immediately_accept(false);
        match signal {
            Ok(Signal::Success(line)) => {
                if line.is_empty() {
                    continue;
                }
                let _ = rl.sync_history();
                osc("133;C");
                let outcome = Python::attach(|py| {
                    let r = exec(py, &line, "<stdin>", true).map_err(|e| report(py, e));
                    run::flush_python(py);
                    r
                });
                match outcome {
                    Err(Outcome::Exit(code)) => return code,
                    Err(Outcome::Interrupted) => println!(), // after the terminal's ^C
                    _ => {}
                }
            }
            Ok(Signal::CtrlD) => return 0,
            Ok(_) => continue,
            Err(e) => {
                eprintln!("prsh: {e}");
                return 1;
            }
        }
    }
}

/// Works on the cursor's line, trimmed (keeping its indentation in a block). To shell mode, it goes
/// in `$()` unless it is one command already; back, one comes out of its `$()` or `$`. The cursor
/// stays on its character.
fn switch_line(mut rl: Reedline, shell: bool) -> Reedline {
    let input = rl.current_buffer_contents();
    let pos = rl.current_insertion_point();
    let start = input[..pos].rfind('\n').map_or(0, |i| i + 1);
    let end = input[pos..].find('\n').map_or(input.len(), |i| pos + i);
    let line = input[start..end].trim();
    let spaces = input[start..end].len() - input[start..end].trim_start().len();
    let indent = input
        .get(start..start + spaces)
        .filter(|_| start > 0)
        .unwrap_or("");
    let pos = (pos - start).saturating_sub(spaces).min(line.len());
    let (line, pos) = match syntax::command(line) {
        Some((text, start)) if !shell => {
            (text.to_string(), pos.saturating_sub(start).min(text.len()))
        }
        None if shell => (format!("$({line})"), pos + 2),
        _ => (line.to_string(), pos),
    };
    let position = start + indent.len() + pos;
    let input = format!("{}{indent}{line}{}", &input[..start], &input[end..]);
    rl.run_edit_commands(&[
        EditCommand::Clear,
        EditCommand::InsertString(input),
        EditCommand::MoveToPosition {
            position,
            select: false,
        },
    ]);
    rl
}

/// Where Alt-. put a word: from which history entry (0 is the newest), where, and the input then.
struct Word {
    entry: usize,
    place: Range<usize>,
    input: String,
}

/// Alt-. puts the last word of the last command at the cursor. Pressed again, with the input as it
/// left it, it puts the one of the command before in its place. Python lines don't count.
fn last_word(rl: &mut Reedline, word: Option<Word>) -> Option<Word> {
    let (input, cursor) = (rl.current_buffer_contents(), rl.current_insertion_point());
    let again = word.filter(|w| w.input == input && w.place.end == cursor);
    let from = again.as_ref().map_or(0, |w| w.entry + 1);
    let history = rl
        .history()
        .search(SearchQuery::everything(SearchDirection::Backward, None));
    let mut found = history
        .unwrap_or_default()
        .into_iter()
        .enumerate()
        .skip(from);
    let Some((entry, text)) =
        found.find_map(|(i, e)| Some((i, complete::last_word(&e.command_line)?.to_string())))
    else {
        return again;
    };
    let start = again.map_or(cursor, |w| w.place.start);
    let end = start + text.len();
    rl.run_edit_commands(&[
        EditCommand::MoveToPosition {
            position: start,
            select: true,
        },
        EditCommand::InsertString(text),
    ]);
    let input = rl.current_buffer_contents().to_string();
    Some(Word {
        entry,
        place: start..end,
        input,
    })
}

/// Enter runs the input, wherever the cursor is, unless it is `unfinished`: then it adds a line
/// after the cursor's, indented like it (one level more after `:`).
fn enter(mut rl: Reedline) -> Reedline {
    let input = rl.current_buffer_contents();
    if !unfinished(input) {
        let input = input.trim_end().to_string();
        rl.run_edit_commands(&[EditCommand::Clear, EditCommand::InsertString(input)]);
        return rl.with_immediately_accept(true); // the next `read_line` returns the input
    }
    let pos = rl.current_insertion_point();
    let start = input[..pos].rfind('\n').map_or(0, |i| i + 1);
    let line = input[start..].split('\n').next().unwrap_or("");
    let mut indent: String = line.chars().take_while(|c| c.is_whitespace()).collect();
    if line.trim_end().ends_with(':') {
        indent.push_str("    ");
    }
    rl.run_edit_commands(&[
        EditCommand::MoveToLineEnd { select: false },
        EditCommand::InsertString(format!("\n{indent}")),
    ]);
    rl
}

/// `str(sys.ps1)` or `str(sys.ps2)`, evaluated before each prompt, when `.prshrc` sets it. If that
/// fails, the traceback is printed and the default is used.
fn python_prompt(py: Python, name: &str) -> Option<String> {
    let value = py.import("sys").ok()?.getattr(name).ok()?;
    let text = value.str().and_then(|s| s.extract());
    run::flush_python(py);
    text.map_err(|e| {
        if let Outcome::Interrupted = report(py, e) {
            println!(); // after the terminal's ^C
        }
    })
    .ok()
}

/// The prompt as text: colors are escape sequences in it, as in Python's own `sys.ps1`.
struct ShellPrompt {
    ps1: String,
    ps2: String,
    /// Shell mode: the space that ends `ps1` shows as a red dot.
    shell: bool,
}

impl Prompt for ShellPrompt {
    fn render_prompt_left(&self) -> Cow<'_, str> {
        match self.ps1.strip_suffix(' ') {
            Some(ps1) if self.shell => Cow::Owned(format!("{ps1}\x1b[91m•\x1b[0m")),
            _ => Cow::Borrowed(&self.ps1),
        }
    }
    fn render_prompt_right(&self) -> Cow<'_, str> {
        Cow::Borrowed("")
    }
    fn render_prompt_indicator(&self, _: PromptEditMode) -> Cow<'_, str> {
        Cow::Borrowed("")
    }
    fn render_prompt_multiline_indicator(&self) -> Cow<'_, str> {
        Cow::Borrowed(&self.ps2)
    }
    fn render_prompt_history_search_indicator(&self, s: PromptHistorySearch) -> Cow<'_, str> {
        let failing = match s.status {
            PromptHistorySearchStatus::Passing => "",
            PromptHistorySearchStatus::Failing => "failing ",
        };
        Cow::Owned(format!("({failing}search: {}) ", s.term))
    }
    fn get_prompt_color(&self) -> Color {
        Color::Default
    }
    fn get_prompt_multiline_color(&self) -> Color {
        Color::Default
    }
}

/// The current directory as shown in the prompt and the title: `~` or its last component, with
/// control characters, which the terminal would act on, shown as `?`.
fn short_dir() -> String {
    let cwd = std::env::current_dir().unwrap_or_default();
    if std::env::var_os("HOME").is_some_and(|h| cwd == h) {
        return "~".into();
    }
    let name = cwd.file_name().unwrap_or(cwd.as_os_str()).to_string_lossy();
    name.replace(char::is_control, "?")
}

fn osc(seq: &str) {
    if unsafe { libc::isatty(1) } == 1 {
        print!("\x1b]{seq}\x1b\\");
        let _ = std::io::stdout().flush();
    }
}

/// Tells the terminal where the prompt starts (OSC 133), the current directory (OSC 7, so new
/// windows open there) and the window title.
fn terminal_marks(host: &str, dir: &str) {
    let cwd = std::env::current_dir().unwrap_or_default();
    let mut path = String::new();
    for &c in cwd.as_os_str().as_bytes() {
        if c.is_ascii_alphanumeric() || b"/._~-".contains(&c) {
            path.push(c as char);
        } else {
            path.push_str(&format!("%{c:02X}"));
        }
    }
    osc("133;A");
    osc(&format!("7;file://{host}{path}"));
    osc(&format!("2;prsh {dir}"));
}

/// Whether Enter should add a line rather than run: an open bracket or quote, a line ending with
/// `:`, or an indented line of a block (an empty line ends the block).
fn unfinished(input: &str) -> bool {
    let code = match syntax::translate(input) {
        Ok(code) => code,
        Err(e) => return e.incomplete,
    };
    let last = input.rsplit('\n').next().unwrap_or("");
    if last.trim().is_empty() {
        return false; // an empty line ends a block
    }
    if last.starts_with([' ', '\t']) {
        return true;
    }
    Python::attach(|py| {
        let builtins = py.import("builtins")?;
        let with_newline = format!("{code}\n"); // a compound statement needs its final newline
        if builtins
            .call_method1("compile", (with_newline, "<stdin>", "single"))
            .is_ok()
        {
            return Ok(false);
        }
        // Not valid yet: codeop tells "could still become valid" (None) from a real error.
        let r = py
            .import("codeop")?
            .call_method1("compile_command", (&code, "<stdin>", "single"));
        PyResult::Ok(r.is_ok_and(|r| r.is_none()))
    })
    .unwrap_or(false)
}
