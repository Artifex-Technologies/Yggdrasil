//! The Users page's system side: who the account is, and changing its password through the system's own `passwd` (so PAM sees the old and the new
//! password, which is how gnome-keyring's login keyring follows the login password; AccountsService's SetPassword has no old password and would leave
//! the keyring behind).

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Account {
    pub login: String,
    pub full_name: String,
    pub uid: u32,
    pub admin: bool,
    pub home: String,
    /// Kept by the operating system (/etc/yggdrasil/protected-accounts): shown, never changed.
    pub protected: bool,
    pub can_login: bool,
    /// sudo does not ask this administrator for the password (a rule Settings wrote).
    pub sudo_nopassword: bool,
    /// The optional groups (see `optional_groups`) it is in.
    pub groups: Vec<String>,
}

/// One line of /etc/passwd ("login:x:1000:1000:Full Name,room,phone:/home/login:/bin/bash").
pub fn parse_passwd(line: &str) -> Option<Account> {
    let f: Vec<&str> = line.trim().split(':').collect();
    if f.len() < 6 {
        return None;
    }
    let shell = f.get(6).copied().unwrap_or("");
    Some(Account {
        login: f[0].to_string(),
        full_name: f[4].split(',').next().unwrap_or("").to_string(),
        uid: f[2].parse().ok()?,
        home: f[5].to_string(),
        can_login: !(shell.ends_with("nologin") || shell.ends_with("/false")),
        ..Default::default()
    })
}

/// The signed-in user's account.
pub fn account() -> Account {
    let login = crate::sys::run("id", &["-un"]).map(|s| s.trim().to_string()).unwrap_or_default();
    let mut a = crate::sys::run("getent", &["passwd", &login])
        .and_then(|l| parse_passwd(&l))
        .unwrap_or(Account { login: login.clone(), ..Default::default() });
    let groups = crate::sys::run("id", &["-Gn"]).unwrap_or_default();
    a.admin = groups.split_whitespace().any(|g| g == "wheel" || g == "sudo");
    a
}

/// The state of gnome-keyring's login keyring as `yggdrasil-keyring-sync --check` reports it ("locked", "unlocked", "noservice", "nokeyring"), or "" without the tool.
pub fn keyring_state() -> String {
    crate::sys::run("yggdrasil-keyring-sync", &["--check"]).map(|s| s.trim().to_string()).unwrap_or_default()
}

/// What to tell the user about a failed change, from what `passwd` printed.
pub fn explain_failure(output: &str) -> String {
    let lower = output.to_lowercase();
    if let Some(i) = lower.find("bad password:") {
        let reason = output[i + "bad password:".len()..].lines().next().unwrap_or("").trim().trim_end_matches('.');
        return format!("The new password is too weak: {}.", reason.to_lowercase());
    }
    if lower.contains("do not match") {
        return "The new passwords don't match.".into();
    }
    if lower.contains("authentication token manipulation error")
        || lower.contains("authentication failure")
        || lower.contains("incorrect password")
    {
        return "The current password is incorrect.".into();
    }
    if lower.contains("locked") {
        return "Too many incorrect attempts. The account is locked for a few minutes.".into();
    }
    "Couldn't change the password.".into()
}

/// Runs `cmdline` (normally `passwd`) in a terminal of its own and answers its three questions (current, new, new again).
pub fn change_password_with(cmdline: &str, current: &str, new: &str) -> Result<(), String> {
    let mut child = Command::new("script")
        .args(["-qefc", cmdline, "/dev/null"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Couldn't run passwd: {e}"))?;
    let buf = Arc::new(Mutex::new(String::new()));
    let reader = {
        let (buf, mut out) = (buf.clone(), child.stdout.take().ok_or("no output")?);
        std::thread::spawn(move || {
            let mut chunk = [0u8; 512];
            while let Ok(n) = out.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                buf.lock().unwrap().push_str(&String::from_utf8_lossy(&chunk[..n]).replace('\r', ""));
            }
        })
    };
    let mut stdin = child.stdin.take().ok_or("no input")?;
    let (mut stage, mut consumed) = (0, 0usize);
    let deadline = Instant::now() + Duration::from_secs(40);
    let result = loop {
        if Instant::now() > deadline {
            let _ = child.kill();
            break Err("passwd isn't responding".to_string());
        }
        if let Ok(Some(status)) = child.try_wait() {
            let _ = reader.join();
            let text = buf.lock().unwrap().clone();
            if std::env::var_os("YGGDRASIL_PW_DEBUG").is_some() {
                eprintln!("passwd exit {:?}, output: {:?}", status, text);
            }
            break if status.success() { Ok(()) } else { Err(explain_failure(&text)) };
        }
        let text = buf.lock().unwrap().clone();
        let fresh = text[consumed.min(text.len())..].to_lowercase();
        if fresh.contains("bad password:") || fresh.contains("do not match") {
            let _ = child.kill();
            break Err(explain_failure(&text));
        }
        let send = |s: &str, stdin: &mut std::process::ChildStdin| stdin.write_all(format!("{s}\n").as_bytes()).and_then(|_| stdin.flush());
        let mut sent = false;
        if stage == 0 && fresh.contains("current password") {
            sent = send(current, &mut stdin).is_ok();
        } else if (stage == 1 && fresh.contains("new password:") && !fresh.contains("retype"))
            || (stage == 2 && fresh.contains("retype new password"))
        {
            sent = send(new, &mut stdin).is_ok();
        }
        if sent {
            stage += 1;
            consumed = text.len();
        }
        std::thread::sleep(Duration::from_millis(60));
    };
    buf.lock().unwrap().clear();
    result
}

/// Changes the signed-in user's password with the system's `passwd`.
pub fn change_password(current: &str, new: &str) -> Result<(), String> {
    change_password_with("passwd", current, new)
}

/// A rough read of how good a new password is, for the form (length only: the system's own rules decide in the end).
pub fn strength(pw: &str) -> (&'static str, f32) {
    let n = pw.chars().count();
    let classes = [
        pw.chars().any(|c| c.is_lowercase()),
        pw.chars().any(|c| c.is_uppercase()),
        pw.chars().any(|c| c.is_ascii_digit()),
        pw.chars().any(|c| !c.is_alphanumeric()),
    ]
    .iter()
    .filter(|b| **b)
    .count();
    match (n, classes) {
        (0, _) => ("", 0.0),
        (1..=7, _) => ("Too short", 0.15),
        (8..=11, 1..=2) => ("Weak", 0.35),
        (8..=11, _) => ("Fair", 0.6),
        (12..=15, 1) => ("Fair", 0.6),
        (12..=15, _) => ("Good", 0.8),
        _ => ("Strong", 1.0),
    }
}

/// Every login account (uid 1000 up) from the text of /etc/passwd and /etc/group; `admin` is membership of wheel.
pub fn parse_accounts(passwd: &str, group: &str) -> Vec<Account> {
    let admins: Vec<&str> = group
        .lines()
        .find(|l| l.starts_with("wheel:"))
        .map(|l| l.rsplit(':').next().unwrap_or("").split(',').filter(|s| !s.is_empty()).collect())
        .unwrap_or_default();
    passwd
        .lines()
        .filter_map(parse_passwd)
        .filter(|a| a.uid >= 1000 && a.uid < 60000)
        .map(|mut a| {
            a.admin = admins.contains(&a.login.as_str());
            a
        })
        .collect()
}

/// Every account and the optional groups this system has (name, what it allows), from the account helper's `list` and `groups`
/// (they need no administrator). Without the helper: the accounts from /etc/passwd, with no access details.
pub fn all() -> (Vec<Account>, Vec<(String, String)>) {
    let helper = "/usr/lib/yggdrasil/account";
    let list = crate::sys::run(helper, &["list"]).and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
    let accounts = match list.as_ref().and_then(|v| v.as_array()) {
        Some(a) => a.iter().filter_map(account_from_json).collect(),
        None => {
            let read = |path| match crate::fixture::get() {
                Some(f) => f.file(path),
                None => std::fs::read_to_string(path).ok(),
            };
            parse_accounts(&read("/etc/passwd").unwrap_or_default(), &read("/etc/group").unwrap_or_default())
        }
    };
    let groups = crate::sys::run(helper, &["groups"]).and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
    let mut groups: Vec<(String, String)> = groups
        .as_ref()
        .and_then(|v| v.as_object())
        .map(|o| o.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string())).collect())
        .unwrap_or_default();
    groups.sort();
    (accounts, groups)
}

fn account_from_json(v: &serde_json::Value) -> Option<Account> {
    Some(Account {
        login: v["login"].as_str()?.to_string(),
        full_name: v["full_name"].as_str().unwrap_or("").to_string(),
        uid: v["uid"].as_u64()? as u32,
        admin: v["admin"].as_bool().unwrap_or(false),
        home: v["home"].as_str().unwrap_or("").to_string(),
        protected: v["protected"].as_bool().unwrap_or(false),
        can_login: v["can_login"].as_bool().unwrap_or(true),
        sudo_nopassword: v["sudo_nopassword"].as_bool().unwrap_or(false),
        groups: v["groups"].as_array().map(|a| a.iter().filter_map(|g| g.as_str().map(str::to_string)).collect()).unwrap_or_default(),
    })
}

/// A login name the helper will accept: 1 to 31 lowercase letters, digits, - or _, starting with a letter.
pub fn valid_login(s: &str) -> bool {
    let mut c = s.chars();
    s.len() <= 31
        && c.next().map(|f| f.is_ascii_lowercase()).unwrap_or(false)
        && c.all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-' || ch == '_')
}

/// A login name suggested from a full name ("Example Person" -> "example").
pub fn suggest_login(full: &str) -> String {
    let first: String = full
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_lowercase()
        .chars()
        .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        .collect();
    if first.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false) {
        String::new()
    } else {
        first
    }
}

/// Runs the account helper (/usr/lib/yggdrasil/account) with the administrator question (pkexec). `stdin` carries a password, never a command line.
/// DONE: what is said when it worked, with what the helper adds to that.
pub fn manage(args: &[&str], stdin: Option<&str>, done: &str) -> Result<String, String> {
    let mut child = Command::new("pkexec")
        .arg("/usr/lib/yggdrasil/account")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("pkexec: {e}"))?;
    if let Some(mut si) = child.stdin.take() {
        if let Some(s) = stdin {
            let _ = si.write_all(s.as_bytes());
            let _ = si.write_all(b"\n");
        }
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    answer(out.status.code(), &String::from_utf8_lossy(&out.stderr), done)
}

fn answer(code: Option<i32>, err: &str, done: &str) -> Result<String, String> {
    let err = err.trim();
    match code {
        Some(0) => Ok(format!("{done} {err}").trim_end().to_string()),
        Some(126) | Some(127) => Err("Nothing was changed. The administrator prompt was canceled or denied.".into()),
        _ => {
            let msg: String = err.trim_start_matches("account: ").chars().take(300).collect();
            Err(if msg.is_empty() { "Couldn't make that change.".to_string() } else { msg })
        }
    }
}

#[cfg(test)]
mod tests {
    /// What could not be done beside the change is said with it.
    #[test]
    fn what_the_helper_says_is_shown() {
        assert_eq!(answer(Some(0), "\n", "sam was removed."), Ok("sam was removed.".into()));
        assert_eq!(answer(Some(0), "The number is free.\n", "sam was removed."), Ok("sam was removed. The number is free.".into()));
        assert_eq!(answer(Some(1), "account: no such account\n", "x"), Err("no such account".into()));
        assert_eq!(answer(Some(1), "", "x"), Err("Couldn't make that change.".into()));
        assert!(answer(Some(126), "", "x").unwrap_err().contains("canceled"));
    }

    #[test]
    fn accounts_come_from_passwd_and_group() {
        let p = "root:x:0:0::/root:/bin/bash\nrobin:x:1000:1000:Robin,,,:/home/robin:/bin/bash\nsam:x:1002:1002:Sam Doe:/home/sam:/bin/bash\nnobody:x:65534:65534::/:/usr/bin/nologin\n";
        let g = "wheel:x:998:robin,claude-agent\nusers:x:985:\n";
        let a = parse_accounts(p, g);
        assert_eq!(a.iter().map(|x| (x.login.as_str(), x.admin)).collect::<Vec<_>>(), vec![("robin", true), ("sam", false)]);
        assert_eq!(a[1].full_name, "Sam Doe");
    }

    #[test]
    fn login_names_are_checked_and_suggested() {
        assert!(valid_login("example") && valid_login("a-b_9"));
        for bad in ["", "Example", "1abc", "a b", "a:b", "a.b", &"x".repeat(32)] {
            assert!(!valid_login(bad), "{bad}");
        }
        assert_eq!(suggest_login("Example Person"), "example");
        assert_eq!(suggest_login("  Ana-Maria O'Neil "), "anamaria");
        assert_eq!(suggest_login("9lives"), "");
    }

    use super::*;

    #[test]
    fn passwd_line_is_read() {
        let a = parse_passwd("robin:x:1000:1000:Z Lothra,,,:/home/robin:/bin/bash").unwrap();
        assert_eq!((a.login.as_str(), a.full_name.as_str(), a.uid, a.home.as_str()), ("robin", "Z Lothra", 1000, "/home/robin"));
        assert!(parse_passwd("broken").is_none());
    }

    #[test]
    fn failures_are_explained_in_plain_words() {
        assert!(explain_failure("BAD PASSWORD: The password is shorter than 8 characters\n")
            .contains("too weak: the password is shorter than 8 characters"));
        assert_eq!(explain_failure("passwd: Authentication token manipulation error"), "The current password is incorrect.");
        assert_eq!(explain_failure("Sorry, passwords do not match."), "The new passwords don't match.");
        assert_eq!(explain_failure("something odd"), "Couldn't change the password.");
    }

    #[test]
    fn strength_reads_length_and_variety() {
        assert_eq!(strength("").0, "");
        assert_eq!(strength("abc").0, "Too short");
        assert_eq!(strength("abcdefgh").0, "Weak");
        assert_eq!(strength("Abcdefg1").0, "Fair");
        assert_eq!(strength("correct horse battery staple").0, "Strong");
    }

    /// The stand-in below, deleted when dropped.
    struct Script(std::path::PathBuf);

    impl Drop for Script {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    /// A stand-in for `passwd` that asks the same three questions and fails in the same ways.
    fn fake_passwd() -> Script {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let p = std::env::temp_dir().join(format!(
            "fake-passwd-{}-{}.sh",
            std::process::id(),
            N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        crate::testkit::write_script(
            &p,
            r#"#!/bin/bash
echo "Changing password for tester."
read -r -s -p "Current password: " cur; echo
[ "$cur" = "cur-pass" ] || { echo "passwd: Authentication token manipulation error"; exit 10; }
read -r -s -p "New password: " new; echo
if [ ${#new} -lt 8 ]; then echo "BAD PASSWORD: The password is shorter than 8 characters"; read -r -s -p "New password: " x; echo; exit 10; fi
read -r -s -p "Retype new password: " again; echo
[ "$new" = "$again" ] || { echo "Sorry, passwords do not match."; exit 10; }
echo "passwd: password updated successfully"
"#,
        );
        Script(p)
    }

    #[test]
    fn the_right_answers_change_the_password() {
        let f = fake_passwd();
        assert_eq!(change_password_with(f.0.to_str().unwrap(), "cur-pass", "a-new-pass-1"), Ok(()));
    }

    #[test]
    fn a_wrong_current_password_is_reported() {
        let f = fake_passwd();
        assert_eq!(
            change_password_with(f.0.to_str().unwrap(), "nope", "a-new-pass-1"),
            Err("The current password is incorrect.".to_string())
        );
    }

    #[test]
    fn a_weak_new_password_is_reported_with_the_reason() {
        let f = fake_passwd();
        let e = change_password_with(f.0.to_str().unwrap(), "cur-pass", "short").unwrap_err();
        assert!(e.contains("too weak"), "{e}");
    }
}
