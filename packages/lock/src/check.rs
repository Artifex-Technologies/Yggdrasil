//! A password's check, on a thread of its own. PAM takes its time (pam_unix some two seconds over a wrong one), and the lock
//! screen goes on meanwhile: it reads what the compositor sends, which throws out a program that does not, covers a screen that
//! comes and draws the clock. What is typed before the answer is there is kept for the next try.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use calloop::channel::Sender;
use zeroize::Zeroizing;

use crate::auth::Authenticator;
use crate::state::{Key, MAX_LEN};

/// How long a check takes before the lock screen says that it is at it.
pub const SAID_AFTER: Duration = Duration::from_millis(500);

/// Room for the keys typed during a check, in bytes: the longest password in any script, a few of the usual ones.
const ROOM: usize = 4 * MAX_LEN;

/// Starts the thread that checks the passwords it is sent, one at a time, and sends its answers to `answers` (closed should the
/// thread ever end). It is made before the session is locked: a lock screen that could not make one later could not unlock.
pub fn start(auth: Box<dyn Authenticator + Send>, user: String, answers: Sender<bool>) -> std::io::Result<mpsc::Sender<Zeroizing<String>>> {
    let (passwords, asked) = mpsc::channel::<Zeroizing<String>>();
    // PAM's modules have as much stack as on a program's first thread
    std::thread::Builder::new().name("password check".into()).stack_size(8 << 20).spawn(move || {
        for password in asked {
            let ok = auth.check(&user, &password).unwrap_or(false);
            // wiped before the answer is out
            drop(password);
            if answers.send(ok).is_err() {
                return;
            }
        }
    })?;
    Ok(passwords)
}

/// The key a character stands for where keys are kept as text.
pub fn key_of(c: char) -> Key {
    match c {
        '\n' => Key::Enter,
        '\u{8}' => Key::Backspace,
        '\u{1b}' => Key::Escape,
        c => Key::Char(c),
    }
}

/// The check under way, and the keys typed meanwhile.
pub struct Check {
    pub since: Instant,
    /// it takes so long that the screen says so
    pub said: bool,
    /// The keys as text (`key_of`). Its room is there from the start: a string that grows leaves copies of what it held behind.
    typed: Zeroizing<String>,
}

impl Check {
    pub fn new(since: Instant) -> Check {
        Check { since, said: false, typed: Zeroizing::new(String::with_capacity(ROOM)) }
    }

    /// A key typed before the answer is there. With no room left it is dropped, as a character too many of a password is.
    pub fn key(&mut self, k: Key) {
        let c = match k {
            Key::Enter => '\n',
            Key::Backspace => '\u{8}',
            Key::Escape => '\u{1b}',
            // (no key of a password: `Lock::key` takes none either)
            Key::Char(c) if c.is_control() => return,
            Key::Char(c) => c,
        };
        if self.typed.len() + c.len_utf8() <= ROOM {
            self.typed.push(c);
        }
    }

    /// The keys, as they were typed.
    pub fn keys(&self) -> impl Iterator<Item = Key> + '_ {
        self.typed.chars().map(key_of)
    }

    /// How many characters the password they make has so far, for the field to show.
    pub fn dots(&self) -> usize {
        self.keys().fold(0, |n: usize, k| match k {
            Key::Char(_) => (n + 1).min(MAX_LEN),
            Key::Backspace => n.saturating_sub(1),
            Key::Enter | Key::Escape => 0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{Action, Lock};

    /// What the keys typed during a check come to is what the lock itself makes of them after it: the same characters in the
    /// field, the same passwords tried.
    #[test]
    fn keys_typed_during_a_check_count_as_if_typed_after_it() {
        let now = Instant::now();
        for (typed, tries, left) in [
            ("", &[][..], 0),
            ("abc", &[], 3),
            ("ab\u{8}\u{8}\u{8}c", &[], 1),
            ("ab\u{1b}c", &[], 1),
            ("one\ntwo\n\nthree", &["one", "two"], 5),
            ("p\u{e4}ssw\u{f6}rt \u{1f511}\n", &["p\u{e4}ssw\u{f6}rt \u{1f511}"], 0),
        ] {
            let mut c = Check::new(now);
            typed.chars().for_each(|x| c.key(key_of(x)));
            assert_eq!(c.keys().collect::<Vec<_>>(), typed.chars().map(key_of).collect::<Vec<_>>());
            let mut lock = Lock::default();
            let tried: Vec<String> =
                c.keys().filter_map(|k| if let Action::Submit(p) = lock.key(k, now) { Some(p) } else { None }).collect();
            assert_eq!(tried, tries, "{typed:?}");
            assert_eq!((c.dots(), lock.dots()), (left, left), "{typed:?}");
        }
    }

    #[test]
    fn what_is_kept_has_a_limit_and_no_control_characters() {
        let mut c = Check::new(Instant::now());
        // Ctrl+J, Ctrl+H and Ctrl+[ give these: no Enter, no Backspace, no Escape
        "\n\u{8}\u{1b}\u{7}".chars().for_each(|x| c.key(Key::Char(x)));
        assert_eq!(c.keys().count(), 0);
        let room = c.typed.capacity();
        (0..5 * MAX_LEN).for_each(|_| c.key(Key::Char('\u{1f511}')));
        assert_eq!((c.keys().count(), c.dots()), (MAX_LEN, MAX_LEN), "a password as long as one can be");
        c.key(Key::Enter);
        assert_eq!(c.dots(), MAX_LEN, "no key more");
        assert_eq!(c.typed.capacity(), room, "it never grew");
    }

    /// The checks go one after the other, off this thread, each answered; a PAM that fails is no right password.
    #[test]
    fn passwords_are_checked_one_at_a_time_on_the_other_thread() {
        struct Slow(std::thread::ThreadId, std::sync::atomic::AtomicBool);
        impl Authenticator for Slow {
            fn check(&self, user: &str, password: &str) -> Result<bool, String> {
                use std::sync::atomic::Ordering::SeqCst;
                assert_ne!(std::thread::current().id(), self.0);
                assert!(!self.1.swap(true, SeqCst), "two at once");
                std::thread::sleep(Duration::from_millis(20));
                self.1.store(false, SeqCst);
                match password {
                    "broken" => Err("PAM failed".into()),
                    p => Ok(user == "me" && p == "right"),
                }
            }
        }
        let (tx, answers) = calloop::channel::channel();
        let passwords = start(Box::new(Slow(std::thread::current().id(), false.into())), "me".into(), tx).unwrap();
        for p in ["wrong", "broken", "right", "wrong"] {
            passwords.send(Zeroizing::new(p.into())).unwrap();
        }
        let got: Vec<bool> = (0..4).map(|_| answers.recv().unwrap()).collect();
        assert_eq!(got, [false, false, true, false]);
        drop(passwords);
        assert!(answers.recv().is_err(), "the thread ends with the lock screen");
    }
}
