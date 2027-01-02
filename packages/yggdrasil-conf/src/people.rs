//! How a person is shown.

/// The letters for an account without a picture: the first letters of the first and the last word of its full name
/// ("Example User": "EU"), else the first letter of the account's name ("example": "E"), in capitals. Only letters and
/// digits count; None when neither name has one.
pub fn initials(full_name: &str, account: &str) -> Option<String> {
    let first_letter = |w: &str| w.chars().find(|c| c.is_alphanumeric());
    let words: Vec<&str> = full_name.split_whitespace().filter(|w| first_letter(w).is_some()).collect();
    let letters: Vec<char> = match words.as_slice() {
        [] => first_letter(account).into_iter().collect(),
        [one] => first_letter(one).into_iter().collect(),
        [first, .., last] => [first_letter(first), first_letter(last)].into_iter().flatten().collect(),
    };
    let s: String = letters.into_iter().flat_map(char::to_uppercase).collect();
    (!s.is_empty()).then_some(s)
}

/// What a person is called: the full name, its words one space apart, else the account's name.
pub fn called(full_name: &str, account: &str) -> String {
    let words: Vec<&str> = full_name.split(|c: char| c.is_whitespace() || c.is_control()).filter(|w| !w.is_empty()).collect();
    if words.is_empty() {
        account.to_string()
    } else {
        words.join(" ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_person_is_called_by_the_full_name_else_the_account() {
        assert_eq!(called("Example User", "example"), "Example User");
        assert_eq!(called("  Example \t Middle\u{7}User ", "example"), "Example Middle User");
        assert_eq!(called("", "example"), "example");
        assert_eq!(called(" \t", "example"), "example");
    }

    #[test]
    fn initials_come_from_the_full_name_else_the_account() {
        assert_eq!(initials("Example User", "example").as_deref(), Some("EU"));
        assert_eq!(initials("Example Middle User", "example").as_deref(), Some("EU"), "first and last word");
        assert_eq!(initials("example", "x").as_deref(), Some("E"));
        assert_eq!(initials("", "example").as_deref(), Some("E"), "no full name: the account's first letter");
        assert_eq!(initials("- (example) user", "x").as_deref(), Some("EU"), "only letters and digits count");
        assert_eq!(initials("", "_1x").as_deref(), Some("1"));
        assert_eq!(initials("  ", "ñandú").as_deref(), Some("Ñ"));
        assert_eq!(initials("--", "___"), None);
    }
}
