//! The next keys pressed, from the compositor (its control socket's `next-keys`): a shortcut, whose keys never reach a program, or
//! one key by its number, whatever it is. It says them only to the program whose window has the keyboard, and they do nothing else.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Heard {
    /// Keys as shortcuts.conf has them ("Super+Shift+s").
    Shortcut(String),
    /// The kernel's number of a key.
    Key(u32),
    /// Nothing more is told: another window has the keyboard now, or the compositor does not know the question.
    Nothing,
}

/// The question, for as long as this is kept.
pub struct NextKeys {
    to: UnixStream,
    heard: Arc<Mutex<Option<Heard>>>,
}

impl NextKeys {
    /// `then` is called on another thread once there is an answer.
    pub fn ask(ctl: &Path, plain: bool, then: impl FnOnce() + Send + 'static) -> Result<NextKeys, String> {
        let err = |e: std::io::Error| format!("{}: {e}", ctl.display());
        let mut to = UnixStream::connect(ctl).map_err(err)?;
        to.write_all(if plain { b"next-keys plain\n" } else { b"next-keys\n" }).map_err(err)?;
        let from = to.try_clone().map_err(err)?;
        let heard = Arc::new(Mutex::new(None));
        let tell = heard.clone();
        std::thread::spawn(move || {
            let mut line = String::new();
            let _ = BufReader::new(from).take(256).read_line(&mut line);
            *tell.lock().unwrap_or_else(|e| e.into_inner()) = Some(read(line.trim_end()));
            then();
        });
        Ok(NextKeys { to, heard })
    }

    /// None: nothing was pressed yet.
    pub fn heard(&self) -> Option<Heard> {
        self.heard.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

impl Drop for NextKeys {
    fn drop(&mut self) {
        let _ = self.to.shutdown(Shutdown::Both);
    }
}

fn read(line: &str) -> Heard {
    match line.split_once('\t') {
        Some(("shortcut", keys)) => Heard::Shortcut(keys.to_string()),
        Some(("key", n)) => n.parse().map_or(Heard::Nothing, Heard::Key),
        _ => Heard::Nothing,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answers_are_read() {
        assert_eq!(read("shortcut\tSuper+plus"), Heard::Shortcut("Super+plus".into()));
        assert_eq!(read("key\t58"), Heard::Key(58));
        for nothing in ["", "error: unknown command", "key\tx"] {
            assert_eq!(read(nothing), Heard::Nothing, "{nothing}");
        }
    }
}
