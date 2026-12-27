//! The interactive shell: prompt, history, multi-line input, completion, terminal integration.

use crate::{Outcome, complete, exec, read, report, run, set_argv, syntax, why};
use pyo3::prelude::*;
use pyo3::types::IntoPyDict;
use reedline::{
    Color, ColumnarMenu, Completer, EditCommand, Editor, Emacs, ExternalPrinter, FileBackedHistory,
    KeyCode, KeyModifiers, LineBuffer, Menu, MenuBuilder, MenuEvent, MenuSettings, Painter, Prompt,
    PromptEditMode, PromptHistorySearch, PromptHistorySearchStatus, Reedline, ReedlineEvent,
    ReedlineMenu, SearchDirection, SearchQuery, Signal, SimpleMatchHighlighter, Suggestion,
    UndoBehavior, default_emacs_keybindings,
};
use std::borrow::Cow;
use std::ffi::CStr;
use std::io::Write;
use std::mem::ManuallyDrop;
use std::ops::Range;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// What prsh types at the start of each new line, for a command to follow. It is text like any
/// other: to write Python, delete it.
const START: &str = "$ ";

/// `rc`: sets `sys.argv` and runs `~/.prshrc` first. Without it (`-i`), a script just did.
pub fn run(rc: bool) -> i32 {
    run::init_job_control();
    // With a relative HOME, no `.prshrc` and a history in memory only: they would be the current
    // folder's, which may come with what is being worked on.
    let home = std::env::home_dir().filter(|h| h.is_absolute());
    Python::attach(|py| {
        let _ = run::flush_python(py); // what a script (`-i`) printed without a newline
        if !rc {
            return;
        }
        let _ = set_argv(py, vec!["prsh".into()], "".as_ref());
        let Some(rc) = home.as_ref().map(|h| h.join(".prshrc")) else {
            return;
        };
        if rc.exists()
            && let Some(src) = read(&rc)
            && let Err(e) = exec(py, &src, rc.as_ref(), false)
            && let Outcome::Exit(code) = report(py, e)
        {
            crate::exit(Ok(code));
        }
    });

    // Dropped, it would make a history file again that a command has deleted.
    let mut rl = ManuallyDrop::new(editor(history_file(&home)));
    let user = std::env::var("USER").unwrap_or_default();
    let mut host = [0u8; 256];
    unsafe { libc::gethostname(host.as_mut_ptr().cast(), host.len()) };
    let host = CStr::from_bytes_until_nul(&host).unwrap_or_default();
    let host = host.to_string_lossy();

    let mut warned = false; // by the last Ctrl-D, of the jobs left
    loop {
        run::reap_jobs(true);
        let cwd = std::env::current_dir().unwrap_or_default();
        let dir = short_dir(&cwd);
        let (ps1, ps2) = Python::attach(|py| (python_prompt(py, "ps1"), python_prompt(py, "ps2")));
        let prompt = ShellPrompt {
            ps1: ps1.unwrap_or_else(|| format!("\x1b[92m[{user}@{host}:{dir}]\x1b[0m ")),
            ps2: ps2.unwrap_or_default(),
        };
        terminal_marks(&host, &cwd, &dir);
        rl.run_edit_commands(&[EditCommand::InsertString(START.into())]);
        let query = SearchQuery::everything(SearchDirection::Backward, None);
        let history = rl.history().search(query).unwrap_or_default();
        let mut lines = vec![String::new()];
        lines.extend(history.into_iter().map(|e| e.command_line));
        *LINES.lock().unwrap() = (lines, vec![0], None);
        match rl.read_line(&prompt) {
            Ok(Signal::Success(line)) => {
                if line.is_empty() {
                    continue;
                }
                warned = false;
                history_file(&home);
                let _ = rl.sync_history();
                osc("133;C");
                let outcome = Python::attach(|py| {
                    let r = exec(py, &line, "<stdin>".as_ref(), true).map_err(|e| report(py, e));
                    let _ = run::flush_python(py);
                    r
                });
                match outcome {
                    Err(Outcome::Exit(code)) => return code,
                    Err(Outcome::Interrupted) => println!(), // after the terminal's ^C
                    _ => {}
                }
                osc("133;D");
            }
            Ok(Signal::CtrlD) if !warned && !run::job_ids().is_empty() => {
                println!(
                    "There are jobs left ($jobs lists them). Ctrl-D again ends them, and leaves."
                );
                warned = true;
            }
            Ok(Signal::CtrlD) => return 0,
            Ok(_) => continue,
            Err(e) => {
                eprintln!("prsh: {}", why(&e));
                return 1;
            }
        }
    }
}

/// The history's file, which this creates if it isn't there (any more), readable only by the user,
/// like bash's: commands can hold secrets.
fn history_file(home: &Option<PathBuf>) -> Option<PathBuf> {
    let file = home.as_ref()?.join(".prsh_history");
    let _ = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(&file);
    Some(file)
}

/// The line editor: history, keys and completion.
fn editor(history: Option<PathBuf>) -> Reedline {
    let history = history.and_then(|file| {
        FileBackedHistory::with_file(10_000, file.clone())
            .or_else(|e| {
                let e = why(&e);
                eprintln!("prsh: the history isn't saved: {}: {e}", file.display());
                FileBackedHistory::with_file_read_only(10_000, file)
            })
            .ok()
    });
    // The keys that prsh changes. In an open menu, they move or choose, or close it (`Esc`).
    // `HistoryHintComplete` takes the line that Ctrl-R's search found: elsewhere it does nothing, as
    // there are no hints.
    use ReedlineEvent::{
        CtrlD, Edit, Esc, HistoryHintComplete, Menu, MenuAccept, MenuDown, MenuPageNext,
        MenuPagePrevious, MenuUp, Multiple, Right, SearchHistory, Submit, UntilFound,
    };
    let completions = ColumnarMenu::default()
        .with_name("completions")
        .with_text_style(Default::default()) // plain, or the file's color
        .with_match_text_style(Default::default())
        .with_marker("") // in place of the prompt indicator (none), so the line stays put
        .with_word_chars("_-."); // any other one ends the word, and the list with it
    let mut menus = vec![Key(completions, None)];
    let mut call = |function: fn(&mut LineBuffer)| {
        let name = menus.len().to_string();
        let menu = ColumnarMenu::default().with_name(&name);
        menus.push(Key(menu, Some(function)));
        Menu(name)
    };
    let enter = UntilFound(vec![
        MenuAccept,
        HistoryHintComplete,
        Multiple(vec![Esc, call(enter), UntilFound(vec![Right, Submit])]),
    ]);
    let up = UntilFound(vec![MenuUp, call(|i| walk(i, 1))]);
    let down = UntilFound(vec![MenuDown, call(|i| walk(i, -1))]);
    let oldest = UntilFound(vec![MenuPagePrevious, call(|i| walk(i, isize::MAX))]);
    let newest = UntilFound(vec![MenuPageNext, call(|i| walk(i, isize::MIN))]);
    let start = Multiple(vec![Esc, call(to_start)]);
    let word = Multiple(vec![Esc, call(last_word)]);
    let end = Multiple(vec![Esc, call(leave), CtrlD]);
    // One step back, but not before the prompt's `$ `: from there, the second one does nothing.
    let back = vec![EditCommand::Undo, EditCommand::Undo, EditCommand::Redo];
    let undo = Multiple(vec![Edit(back), call(undone)]);
    let tab = Multiple(vec![Esc, Menu("completions".into())]); // afresh each time
    let cut = Edit(vec![EditCommand::CutBigWordLeft]); // up to a space
    let line = Edit(vec![EditCommand::CutFromLineStart]); // not the lines of a block above it
    let part = Edit(vec![EditCommand::CutWordLeft]); // kept for Ctrl-Y
    let found = call(found);
    let mut keys = default_emacs_keybindings();
    for (modifier, key, event) in [
        (KeyModifiers::NONE, KeyCode::Enter, enter.clone()),
        (KeyModifiers::CONTROL, KeyCode::Char('j'), enter), // Enter typed while a command runs
        (KeyModifiers::NONE, KeyCode::Up, up.clone()),
        (KeyModifiers::CONTROL, KeyCode::Char('p'), up),
        (KeyModifiers::NONE, KeyCode::Down, down.clone()),
        (KeyModifiers::CONTROL, KeyCode::Char('n'), down),
        (KeyModifiers::NONE, KeyCode::PageUp, oldest),
        (KeyModifiers::NONE, KeyCode::PageDown, newest),
        (KeyModifiers::NONE, KeyCode::Home, start.clone()),
        (KeyModifiers::CONTROL, KeyCode::Char('a'), start),
        (KeyModifiers::ALT, KeyCode::Char('.'), word),
        (KeyModifiers::CONTROL, KeyCode::Char('d'), end),
        (KeyModifiers::CONTROL, KeyCode::Char('z'), undo),
        (KeyModifiers::NONE, KeyCode::Tab, tab),
        (KeyModifiers::CONTROL, KeyCode::Char('w'), cut),
        (KeyModifiers::CONTROL, KeyCode::Char('u'), line),
        (KeyModifiers::ALT, KeyCode::Backspace, part),
    ] {
        keys.add_binding(modifier, key, event);
    }
    // Ctrl-R's search has its own use for a few keys. As in bash, any other takes the line found,
    // then does its work.
    for (key, event) in keys.clone().get_keybindings() {
        let events = match (key.modifier, key.key_code) {
            (KeyModifiers::NONE, KeyCode::Enter | KeyCode::Esc | KeyCode::Backspace)
            | (KeyModifiers::CONTROL, KeyCode::Char('g' | 'h' | 'j')) => {
                vec![event.clone(), found.clone()]
            }
            _ => vec![HistoryHintComplete, found.clone(), event.clone()],
        };
        keys.add_binding(key.modifier, key.key_code, Multiple(events));
    }
    let search = Multiple(vec![call(search), SearchHistory]);
    keys.add_binding(KeyModifiers::CONTROL, KeyCode::Char('r'), search);
    // Errors of completion files are printed above the line being edited. They are sent while a
    // key is handled, and reedline prints them right after it, so it needn't wake up to look.
    let errors = ExternalPrinter::default();
    let _ = complete::ERRORS.set(errors.sender());
    let rl = Reedline::create()
        .use_bracketed_paste(true)
        // Else each prompt asks the terminal where the cursor is, and once an answer comes late,
        // they all take the one before theirs: they are drawn over the output above.
        .with_frame_painter(true)
        // Colors for any background. By default the text is white, and so is what is selected.
        .with_highlighter(Box::new(SimpleMatchHighlighter::default()))
        .with_visual_selection_style(Color::Default.reverse())
        .with_history(Box::new(history.unwrap_or_default())) // in memory only
        .with_external_printer(errors)
        .with_poll_interval(std::time::Duration::from_secs(3600))
        .with_completer(Box::new(complete::Shell))
        .with_quick_completions(true)
        .with_partial_completions(true)
        .with_edit_mode(Box::new(Emacs::new(keys)));
    menus.into_iter().fold(rl, |rl, key| {
        rl.with_menu(ReedlineMenu::EngineCompleter(Box::new(key)))
    })
}

/// What a key opens. For Tab it's the menu of completions, which is closed when it has none: open,
/// it would keep the arrows for itself. Other keys call a function on the input, which to reedline
/// is a menu too, always empty. A host command, which it has for this, leaves `read_line` and can
/// lose the keys typed next.
struct Key(ColumnarMenu, Option<fn(&mut LineBuffer)>);

#[rustfmt::skip]
impl Menu for Key {
    fn is_active(&self) -> bool { self.0.is_active() && !self.get_values().is_empty() }
    fn update_values(&mut self, editor: &mut Editor, completer: &mut dyn Completer) {
        let Some(function) = self.1 else { return self.0.update_values(editor, completer) };
        let before = editor.line_buffer().clone();
        let mut after = before.clone();
        function(&mut after);
        if after != before {
            // Ctrl-Z goes back to the text `before`. If only the cursor moved, there is none.
            let moved = after.get_buffer() == before.get_buffer();
            let undo = if moved { UndoBehavior::MoveCursor } else { UndoBehavior::CreateUndoPoint };
            editor.edit_buffer(|input| *input = after, UndoBehavior::MoveCursor);
            editor.edit_buffer(|_| (), undo);
        }
    }
    // The rest is reedline's.
    fn settings(&self) -> &MenuSettings { self.0.settings() }
    fn set_active(&mut self, active: bool) { self.0.set_active(active) }
    fn clear_input(&mut self) { self.0.clear_input() }
    fn menu_event(&mut self, event: MenuEvent) { self.0.menu_event(event) }
    fn can_quick_complete(&self) -> bool { self.0.can_quick_complete() }
    fn can_partially_complete(&mut self, new: bool, e: &mut Editor, c: &mut dyn Completer) -> bool {
        self.0.can_partially_complete(new, e, c)
    }
    fn reset_position(&mut self) { self.0.reset_position() }
    fn update_working_details(&mut self, e: &mut Editor, c: &mut dyn Completer, p: &Painter) {
        self.0.update_working_details(e, c, p)
    }
    fn replace_in_buffer(&self, editor: &mut Editor) { self.0.replace_in_buffer(editor) }
    fn menu_required_lines(&self, columns: u16) -> u16 { self.0.menu_required_lines(columns) }
    fn menu_string(&self, lines: u16, colors: bool) -> String { self.0.menu_string(lines, colors) }
    fn min_rows(&self) -> u16 { self.0.min_rows() }
    fn get_values(&self) -> &[Suggestion] { self.0.get_values() }
}

/// What the keys keep until the next prompt: all the lines (the one being typed, then those of the
/// history, newest first), the places of those shown so far, and the last word that Alt-. put.
static LINES: Mutex<(Vec<String>, Vec<usize>, Option<Word>)> = Mutex::new((vec![], vec![], None));

/// Up (1) and Down (-1) show the line this far, but go through a block's own lines first. As in
/// bash, a line that was edited stays so when another is shown.
fn walk(input: &mut LineBuffer, by: isize) {
    input.clear_selection();
    let (lines, shown, _) = &mut *LINES.lock().unwrap();
    let place = shown[shown.len() - 1];
    let to = place.saturating_add_signed(by).min(lines.len() - 1);
    if by == 1 && !input.is_cursor_at_first_line() {
        input.move_line_up();
    } else if by == -1 && !input.is_cursor_at_last_line() {
        input.move_line_down();
    } else if to != place {
        shown.push(to);
        lines[place] = input.get_buffer().to_string();
        input.set_buffer(lines[to].clone());
        if by > 0 {
            // At the end of a block's first line, for the next Up to leave the block.
            input.move_to_start();
            input.move_to_line_end();
        }
    }
}

/// Ctrl-Z may bring back a line from before an Up or a Down: the next one goes on from there.
fn undone(input: &mut LineBuffer) {
    let (lines, shown, _) = &mut *LINES.lock().unwrap();
    let back = shown.iter().rposition(|&i| lines[i] == input.get_buffer());
    shown.truncate(back.map_or(shown.len(), |i| i + 1));
}

/// Ctrl-R's search starts. The line is kept for Down, and its place, shown twice, is for `found`.
fn search(input: &mut LineBuffer) {
    let (lines, shown, _) = &mut *LINES.lock().unwrap();
    let place = shown[shown.len() - 1];
    lines[place] = input.get_buffer().to_string();
    shown.push(place);
}

/// The search ended: Up and Down go on from the line it found, if any.
fn found(input: &mut LineBuffer) {
    let (lines, shown, _) = &mut *LINES.lock().unwrap();
    let before = shown.len();
    shown.dedup();
    let text = input.get_buffer();
    if shown.len() < before && lines[shown[shown.len() - 1]] != text {
        shown.extend((1..lines.len()).find(|&i| lines[i] == text));
    }
}

/// Where Alt-. put a word: from which of the lines, where, and the input then.
struct Word {
    line: usize,
    place: Range<usize>,
    input: String,
}

/// Alt-. puts the last word of the last command at the cursor. Pressed again, with the input as it
/// left it, it puts the one of the command before in its place. Lines without one don't count.
fn last_word(input: &mut LineBuffer) {
    let (lines, _, last) = &mut *LINES.lock().unwrap();
    let cursor = input.insertion_point();
    let again = last
        .as_ref()
        .filter(|w| w.input == input.get_buffer() && w.place.end == cursor);
    let from = again.map_or(0, |w| w.line) + 1;
    let mut older = lines.iter().enumerate().skip(from);
    if let Some((line, word)) = older.find_map(|(i, line)| Some((i, syntax::last_word(line)?))) {
        let start = again.map_or(cursor, |w| w.place.start);
        input.replace_range(start..cursor, word);
        input.set_insertion_point(start + word.len());
        *last = Some(Word {
            line,
            place: start..start + word.len(),
            input: input.get_buffer().to_string(),
        });
    }
}

/// Ctrl-A goes to the start of the cursor's line: after its `$ `, and from there before it.
fn to_start(input: &mut LineBuffer) {
    let line = input.line_start_index();
    let text = &input.get_buffer()[line..];
    let command = text.trim_start_matches([' ', '\t']).strip_prefix(START);
    let text = line + command.map_or(0, |command| text.len() - command.len());
    let again = input.insertion_point() == text;
    input.set_insertion_point(if again { line } else { text });
}

/// Ctrl-D leaves when the input is empty, or a bare `$ `, which this empties.
fn leave(input: &mut LineBuffer) {
    if input.get_buffer() == START {
        input.clear();
    }
}

/// Enter runs the input, wherever the cursor is, unless more can follow: then it adds a line after
/// the cursor's, indented like it (one level more after `:`).
fn enter(input: &mut LineBuffer) {
    let typed = input.get_buffer().to_string();
    let text = match typed.as_bytes() {
        // A pasted command has a `$ ` or a sign of its own: the one that prsh typed is too many.
        [b'$', b' ', b'$', c, ..] if *c == b' ' || syntax::SIGNS.contains(c) => &typed[2..],
        _ => &typed,
    };
    let code = syntax::translate(text);
    let more = match &code {
        Ok(code) => unfinished(text, code),
        Err(e) => e.incomplete, // in a command, or a string
    };
    if !more {
        let end = text.trim_end(); // but a `\` keeps what comes after it
        let text = if end.ends_with('\\') { text } else { end };
        return input.set_buffer(if text == "$" { "" } else { text }.into()); // a bare `$ `
    }
    let (start, end) = (input.line_start_index(), input.find_current_line_end());
    let line = &typed[start..end];
    let before = syntax::translate(&typed[..start]);
    if end < typed.len() && line.trim().is_empty() && code.is_ok() && before.is_ok() {
        // An empty line runs the block above its other lines too, where it isn't kept.
        input.set_buffer(typed[..start].to_string() + &typed[end + 1..] + "\n");
        return enter(input);
    }
    let mut indent: String = line.chars().take_while(|c| c.is_whitespace()).collect();
    if code.is_ok() && line.trim_end().ends_with(':') {
        indent.push_str("    ");
    }
    input.move_to_line_end();
    input.insert_str(&format!("\n{indent}"));
    input.move_left(); // so that `Right` can move, and the input isn't submitted
}

/// `str(sys.ps1)` or `str(sys.ps2)`, evaluated before each prompt, when `.prshrc` sets it. If that
/// fails, the traceback is printed and the default is used.
fn python_prompt(py: Python, name: &str) -> Option<String> {
    let value = py.import("sys").ok()?.getattr(name).ok()?;
    // Without the marks that readline needs around its colors.
    let text = value.str().and_then(|s| s.extract::<std::ffi::OsString>());
    let text = text.map(|text| text.to_string_lossy().replace(['\x01', '\x02'], ""));
    let _ = run::flush_python(py);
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
}

impl Prompt for ShellPrompt {
    fn render_prompt_left(&self) -> Cow<'_, str> {
        Cow::Borrowed(&self.ps1)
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
fn short_dir(cwd: &Path) -> String {
    if std::env::home_dir().is_some_and(|h| h.canonicalize().is_ok_and(|h| cwd == h)) {
        return "~".into();
    }
    let name = cwd.file_name().unwrap_or(cwd.as_os_str()).to_string_lossy();
    name.replace(char::is_control, "?")
}

fn osc(seq: &str) {
    let mut out = std::io::stdout();
    let _ = write!(out, "\x1b]{seq}\x1b\\").and_then(|()| out.flush());
}

/// Tells the terminal where the prompt starts (OSC 133, as where a command's output starts and
/// ends), the current directory (OSC 7, so new windows open there) and the window title.
fn terminal_marks(host: &str, cwd: &Path, dir: &str) {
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

/// Whether more can follow `input`, whose Python is `code`: an open bracket, a line ending with
/// `:`, or an indented line of a block (an empty line ends the block).
fn unfinished(input: &str, code: &str) -> bool {
    let last = input.rsplit('\n').next().unwrap_or("");
    let mut code = code.to_string();
    let block = last.starts_with([' ', '\t']) && !last.trim().is_empty() && input.contains('\n');
    if !block && !last.ends_with('\\') {
        code.push('\n'); // a block that ends there is whole
    }
    // A paste may hold several statements, which "single" doesn't take.
    let mode = if block { "single" } else { "exec" };
    let more = Python::attach(|py| {
        let names = [("code", &*code), ("mode", mode)].into_py_dict(py)?;
        py.run(MORE, Some(&names), None)?;
        names.as_any().get_item("more")?.extract()
    });
    more.unwrap_or(block) // an error shows when it runs, and the rest of a block may mend it
}

/// Whether more lines can follow `code`. Its warnings come when it runs.
const MORE: &CStr = c"
import codeop, warnings
with warnings.catch_warnings(action='ignore'):
    more = codeop.compile_command(code, '<stdin>', mode) is None
";
