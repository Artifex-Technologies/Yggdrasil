//! Whom the lock screen and the login screen name (YGG-862): the person's full name, as Settings > Users has it, or the account's own
//! name where there is none. Everything else (the sign-in, the check of the password, the picture) goes by the account's own name.

use crate::draw::Fonts;
use yggdrasil_conf::people::{called, initials};

/// As long as Settings lets a full name be: every design has room for it, at every text size.
const LONGEST: usize = 60;

pub struct Named {
    /// The name on the screen.
    pub shown: String,
    /// Drawn in place of a missing picture.
    pub initials: Option<String>,
}

/// An account's line in /etc/passwd: its name, and the full name, which is the first part of the comment ("Example User,,,": "Example
/// User").
fn names(line: &[&str]) -> Option<(String, String)> {
    let full = line.get(4)?.split(',').next().unwrap_or("").trim();
    Some((line[0].to_string(), full.to_string()))
}

/// The accounts in PASSWD (what /etc/passwd says) that a person can sign in to, with their full names: user ids from 1000, with a real
/// shell.
pub fn accounts(passwd: &str) -> Vec<(String, String)> {
    let person = |p: &Vec<&str>| {
        let id = p.get(2).and_then(|id| id.parse::<u32>().ok());
        p.len() > 6 && id.is_some_and(|id| (1000..60000).contains(&id)) && !p[6].ends_with("nologin") && !p[6].ends_with("false")
    };
    passwd.lines().map(|l| l.split(':').collect::<Vec<_>>()).filter(person).filter_map(|p| names(&p)).collect()
}

/// How these accounts are shown, in their order. A full name that the font can't write is as good as none. Two that would read the same
/// have the account's name after the person's, so that a password isn't typed for somebody else.
pub fn named(fonts: &Fonts, accounts: &[(String, String)]) -> Vec<Named> {
    let written = |full: &String| if fonts.can_write(&called(full, "")) { full.clone() } else { String::new() };
    let people: Vec<(String, String)> = accounts.iter().map(|(account, full)| (account.clone(), written(full))).collect();
    let all: Vec<String> = people.iter().map(|(account, full)| at_most(&called(full, account), LONGEST)).collect();
    let show = |((account, full), name): (&(String, String), &String)| {
        let twice = name != account && all.iter().filter(|n| *n == name).count() > 1;
        let shown = if twice {
            format!("{} ({account})", at_most(name, LONGEST.saturating_sub(account.chars().count() + 3)))
        } else {
            name.clone()
        };
        Named { shown, initials: initials(full, account) }
    };
    people.iter().zip(&all).map(show).collect()
}

/// The same of ACCOUNT alone, which need not be one of a person's: the lock screen's.
#[allow(dead_code)] // the lock's
pub fn own(fonts: &Fonts, passwd: &str, account: &str) -> Named {
    let mut all = accounts(passwd);
    let at = all.iter().position(|a| a.0 == account).unwrap_or_else(|| {
        let mut lines = passwd.lines().map(|l| l.split(':').collect::<Vec<_>>());
        let its = lines.find(|p| p[0] == account).and_then(|p| names(&p));
        all.push(its.unwrap_or_else(|| (account.to_string(), String::new())));
        all.len() - 1
    });
    named(fonts, &all).swap_remove(at)
}

/// `name`, or its beginning with an ellipsis, in no more than `most` letters.
fn at_most(name: &str, most: usize) -> String {
    if name.chars().count() <= most {
        return name.to_string();
    }
    let start: String = name.chars().take(most.saturating_sub(1)).collect();
    format!("{}…", start.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PASSWD: &str = "root:x:0:0:Root:/root:/bin/bash\nexample:x:1000:1000:Example User,,,:/home/example:/bin/bash\n\
        demo:x:1001:1001::/home/demo:/bin/zsh\nother:x:1002:1002: Example  User :/home/other:/bin/bash\n\
        service:x:1003:1003:A Service:/:/usr/bin/nologin\nshut:x:1004:1004:Shut:/:/bin/false\n\
        nobody:x:65534:65534:Kernel Overflow User:/:/usr/bin/nologin\nbroken:x\n";

    fn pair(a: &str, b: &str) -> (String, String) {
        (a.into(), b.into())
    }

    fn shown(fonts: &Fonts, accounts: &[(&str, &str)]) -> Vec<String> {
        let accounts: Vec<_> = accounts.iter().map(|(a, f)| pair(a, f)).collect();
        named(fonts, &accounts).into_iter().map(|n| n.shown).collect()
    }

    #[test]
    fn the_accounts_of_people_with_their_full_names() {
        assert_eq!(accounts(PASSWD), [pair("example", "Example User"), pair("demo", ""), pair("other", "Example  User")]);
        assert!(accounts("").is_empty());
    }

    #[test]
    fn a_person_is_shown_by_the_full_name_and_two_of_the_same_are_told_apart() {
        let Some(fonts) = Fonts::load() else {
            eprintln!("skipped: no fonts (fc-match)");
            return;
        };
        let shown = |accounts: &[(&str, &str)]| shown(&fonts, accounts);
        assert_eq!(shown(&[("example", "Example User"), ("demo", "")]), ["Example User", "demo"]);
        assert_eq!(shown(&[("a", "Example User"), ("b", " Example  User"), ("c", "")]), ["Example User (a)", "Example User (b)", "c"]);
        // (nobody's full name passes for another's account)
        assert_eq!(shown(&[("a", "demo"), ("demo", "")]), ["demo (a)", "demo"]);
        // no longer than the designs have room for
        let long = "Example ".repeat(9);
        assert_eq!(shown(&[("a", &long)]), [format!("{}Exa\u{2026}", "Example ".repeat(7))]);
        let two = shown(&[("a", &long), ("another", &long)]);
        assert!(two[0].ends_with("\u{2026} (a)") && two[1].ends_with("\u{2026} (another)"), "{two:?}");
        assert!(two.iter().all(|n| n.chars().count() <= LONGEST), "{two:?}");
    }

    /// One that would come out as boxes is left out, and its initials with it.
    #[test]
    fn a_full_name_that_the_font_cannot_write_is_as_good_as_none() {
        let Some(fonts) = Fonts::load() else {
            eprintln!("skipped: no fonts (fc-match)");
            return;
        };
        let all = named(&fonts, &[pair("a", "Zo\u{eb} \u{141}ukasz"), pair("b", "\u{5d0}\u{5d1}"), pair("c", "Example \u{f8ff0}")]);
        let said: Vec<_> = all.iter().map(|n| (n.shown.as_str(), n.initials.as_deref())).collect();
        assert_eq!(said, [("Zo\u{eb} \u{141}ukasz", Some("Z\u{141}")), ("b", Some("B")), ("c", Some("C"))]);
    }

    /// The lock screen says what the login screen said.
    #[test]
    fn the_lock_screen_names_its_own_account_as_the_login_screen_does() {
        let Some(fonts) = Fonts::load() else {
            eprintln!("skipped: no fonts (fc-match)");
            return;
        };
        let all = accounts(PASSWD);
        for ((account, _), login) in all.iter().zip(named(&fonts, &all)) {
            let lock = own(&fonts, PASSWD, account);
            assert_eq!((lock.shown, lock.initials), (login.shown, login.initials), "{account}");
        }
        let shown = |account: &str| own(&fonts, PASSWD, account).shown;
        assert_eq!(shown("other"), "Example User (other)");
        // one that the login screen doesn't list, and one that /etc/passwd doesn't have
        assert_eq!([shown("nobody"), shown("stranger"), shown("broken")], ["Kernel Overflow User", "stranger", "broken"]);
    }
}
