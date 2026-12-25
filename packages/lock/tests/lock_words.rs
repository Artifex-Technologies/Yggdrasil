//! What yggdrasil-lock does with words beside it. Without `--preview` and `--help` it locks the session, so it gets no display here.

use std::process::{Command, Output};

fn lock(words: &[&str]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_yggdrasil-lock"));
    c.args(words).env_clear().env("XDG_RUNTIME_DIR", "/nonexistent").output().unwrap()
}

#[test]
fn help_locks_nothing() {
    for word in [&["--help"][..], &["-h"], &["--no-such-word", "-h"]] {
        let o = lock(word);
        // (2: it looked for a display to lock)
        assert_eq!(o.status.code(), Some(0), "{word:?}: {o:?}");
        assert!(String::from_utf8_lossy(&o.stdout).contains("--preview DESIGN --out FILE"), "{o:?}");
    }
    // any other word is not looked at: it locks, since a lock screen that does not come up would be worse
    for words in [&[][..], &["--no-such-word"]] {
        let o = lock(words);
        assert_eq!(o.status.code(), Some(2), "{words:?}: {o:?}");
        assert!(String::from_utf8_lossy(&o.stderr).contains("no Wayland display"), "{o:?}");
    }
}
