mod types;
mod shell;

use types::*;
use shell::*;

use termion;
use termion::input::TermRead;
use termion::event::Key;

use std::io::{stdin, stdout, Read, Write};
use termion::color;
use termion::raw::IntoRawMode;

fn print_prompt(stdout: &mut impl Write, mode: &CommandType) {
    let current_dir = std::env::current_dir().unwrap_or_default();
    let mut dir_name = current_dir.file_name().unwrap_or_default();
    if dir_name.is_empty() {
        dir_name = current_dir.as_os_str();
    }
    let user = std::env::var("USER").unwrap_or_default();
    write!(stdout, "{}{}[{}:{}] {}{}{}>{} ", 
            termion::color::Fg(color::Green), termion::style::Bold,
            user, dir_name.to_string_lossy(), 
            termion::color::Fg(color::Yellow),
            mode,
            termion::color::Fg(color::Green),
            termion::style::Reset
        ).unwrap();
}

// get cursor position
macro_rules! get_cursor_pos {($stdout:expr) => {
    {
        termion::cursor::DetectCursorPos::cursor_pos(&mut $stdout).unwrap()
    }
};
}

macro_rules! push_cursor {($stdout:expr) => {
    {
        write!($stdout, "{}", termion::cursor::Save).unwrap();
    }
};
}

macro_rules! pop_cursor {($stdout:expr) => {
    {
        write!($stdout, "{}", termion::cursor::Restore).unwrap();
    }
};
}

macro_rules! cursor_left {($stdout:expr, $n:expr) => {
    {   
        if $n >0 {
            write!($stdout, "{}", termion::cursor::Left($n)).unwrap();
        }
    }
};
}

macro_rules! cursor_right {($stdout:expr, $n:expr) => {
    {   
        if $n >0 {
            write!($stdout, "{}", termion::cursor::Right($n)).unwrap();
        }
    }
};
}

macro_rules! cursor_goto {($stdout:expr, $x:expr, $y:expr) => {
    {
        write!($stdout, "{}", termion::cursor::Goto($x, $y)).unwrap();
    }
};
}


fn main() {
    let python_state = shell::init_python().expect("Failed to initialize Python");

    let stdout = stdout();
    let mut stdout = stdout.lock().into_raw_mode().unwrap();
    let stdin = stdin();
    let stdin = stdin.lock();

    // default mode is shell
    let mut mode = CommandType::Shell;

    // print initial prompt and get cursor position
    print_prompt(&mut stdout, &mode);
    stdout.flush().unwrap();
    let (mut prompt_x, mut prompt_y) = get_cursor_pos!(stdout);

    // main input loop
    let mut keys = stdin.keys();
    let mut buffer = String::new();
    let mut buffer_tmp = String::new();
    let mut buffer_pos = 0;
    let mut history: Vec<String> = Vec::new();
    let mut history_index: Option<usize> = None;
    loop {
        // get cursor position

        let key = keys.next().unwrap().unwrap();
        match key {

            // exit on Ctrl-D
            Key::Ctrl('d') => break,

            // change mode on Ctrl-T
            Key::Ctrl('t') => {
                // toggle mode
                mode = match mode {
                    CommandType::Shell => CommandType::Python,
                    CommandType::Python => CommandType::Shell,
                };

                // change indicator
                push_cursor!(stdout);
                cursor_goto!(stdout, prompt_x-3, prompt_y);
                write!(stdout, "{}{}", termion::color::Fg(color::Yellow), termion::style::Bold).unwrap();
                write!(stdout, "{}", mode).unwrap();
                write!(stdout, "{}", termion::style::Reset).unwrap();
                pop_cursor!(stdout);
            }

            // move to beginning of line
            Key::Ctrl('a') => {
                cursor_left!(stdout, buffer_pos as u16);
                buffer_pos = 0;  
            }

            // move to end of line
            Key::Ctrl('e') => {
                let to_move = buffer.len() - buffer_pos;
                cursor_right!(stdout, to_move as u16);
                buffer_pos = buffer.len();
            }

            // enter key -> execute buffer
            Key::Char('\n') => {
                // save to history
                if !buffer.trim().is_empty() {
                    history.push(buffer.clone());
                    history_index = None;
                }

                write!(stdout, "\r\n").unwrap();

                stdout.suspend_raw_mode().unwrap();
                exec_buffer(&mut stdout, &buffer, &mode, &python_state);
                stdout.activate_raw_mode().unwrap();

                print_prompt(&mut stdout, &mode);
                buffer.clear();
                buffer_pos = 0;
                (prompt_x, prompt_y) = get_cursor_pos!(stdout);
            }

            // regular character input
            Key::Char(c) => {
                buffer.insert(buffer_pos, c);
                buffer_pos += 1;

                push_cursor!(stdout);
                for ch in buffer.chars().skip(buffer_pos - 1) {
                    write!(stdout, "{}", ch).unwrap();
                }
                pop_cursor!(stdout);

                cursor_right!(stdout, 1);
            }
            
            // backspace key
            Key::Backspace => {
                if buffer_pos > 0 {
                    buffer.remove(buffer_pos - 1);
                    buffer_pos -= 1;
                    
                    cursor_left!(stdout, 1);

                    push_cursor!(stdout);
                    for ch in buffer.chars().skip(buffer_pos) {
                        write!(stdout, "{}", ch).unwrap();
                    }
                    write!(stdout, " ").unwrap(); // clear last char
                    pop_cursor!(stdout);
                }
            }

            // delete key
            Key::Delete => {
                if buffer_pos < buffer.len() {
                    buffer.remove(buffer_pos);
                    
                    push_cursor!(stdout);
                    for ch in buffer.chars().skip(buffer_pos) {
                        write!(stdout, "{}", ch).unwrap();
                    }
                    write!(stdout, " ").unwrap(); // clear last char
                    pop_cursor!(stdout);
                }
            }

            // left arrow key
            Key::Left => {
                if buffer_pos > 0 {
                    buffer_pos -= 1;
                    cursor_left!(stdout, 1);
                }

            }
            
            // right arrow key
            Key::Right => {
                if buffer_pos < buffer.len() {
                    buffer_pos += 1;
                    cursor_right!(stdout, 1);
                }
            }

            // up arrow key -> previous history
            Key::Up => {
                if history.is_empty() {
                    continue;
                }

                if let Some(idx) = history_index {
                    if idx > 0 {
                        history_index = Some(idx - 1);
                    }
                } else {
                    history_index = Some(history.len() - 1);
                    buffer_tmp   = buffer.clone();
                }

                if let Some(idx) = history_index {
                    // clear current line
                    cursor_left!(stdout, buffer_pos as u16);
                    write!(stdout, "{}", termion::clear::UntilNewline).unwrap();

                    // set buffer to history entry
                    buffer = history[idx].clone();
                    buffer_pos = buffer.len();

                    // print new buffer
                    write!(stdout, "{}", buffer).unwrap();
                }
            }

            // down arrow key -> next history
            Key::Down => {
                if history.is_empty() {
                    continue;
                }

                if let Some(idx) = history_index {
                    if idx + 1 < history.len() {
                        history_index = Some(idx + 1);
                    } else {
                        history_index = None;
                    }
                } else {
                    continue;
                }

                // clear current line
                cursor_left!(stdout, buffer_pos as u16);
                write!(stdout, "{}", termion::clear::UntilNewline).unwrap();

                // set buffer to history entry or tmp
                if let Some(idx) = history_index {
                    buffer = history[idx].clone();
                } else {
                    buffer = buffer_tmp.clone();
                }
                buffer_pos = buffer.len();

                // print new buffer
                write!(stdout, "{}", buffer).unwrap();
            }


            _ => {}
        }

        stdout.flush().unwrap();
    }


}