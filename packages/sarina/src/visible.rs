//! An approval card's text shown exactly as it would be sent, with nothing hidden in it: every control character (but the
//! line break and the tab), every format character (zero-width spaces and joiners, the marks that turn text around, tags)
//! and the other invisible fillers is written out as `\x1b` or `\u{202e}`, and a backslash of the text's own is doubled,
//! so a text that spells `\x1b` out is not mistaken for the character. The same rule as Sarina's core (`gotext::visible`);
//! the card says when it changed anything. The window draws every other text from the host through `written_out` too.

/// Unicode's format characters (category Cf), as they stand in Unicode 16.
fn format_char(u: u32) -> bool {
    matches!(u,
        0xAD | 0x600..=0x605 | 0x61C | 0x6DD | 0x70F | 0x890..=0x891 | 0x8E2 | 0x180E | 0x200B..=0x200F | 0x202A..=0x202E
        | 0x2060..=0x2064 | 0x2066..=0x206F | 0xFEFF | 0xFFF9..=0xFFFB | 0x110BD | 0x110CD | 0x13430..=0x1343F
        | 0x1BCA0..=0x1BCA3 | 0x1D173..=0x1D17A | 0xE0001 | 0xE0020..=0xE007F)
}

/// A character that is not seen, or that changes how the text around it is seen.
pub fn hidden(c: char) -> bool {
    let u = c as u32;
    (c.is_control() && c != '\n' && c != '\t')
        || format_char(u)
        || matches!(u,
            0x2028 | 0x2029 | 0x034F | 0x115F | 0x1160 | 0x17B4 | 0x17B5 | 0x180B..=0x180D | 0x180F | 0x3164 | 0xFE00..=0xFE0F
            | 0xFFA0 | 0xE0000..=0xE0FFF)
}

/// Whether `s` holds anything `hidden`.
pub fn has_hidden(s: &str) -> bool {
    s.chars().any(hidden)
}

/// `s` with every hidden character written out; a text with none is returned as it is.
pub fn written_out(s: &str) -> String {
    if !has_hidden(s) {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len() + 16);
    for c in s.chars() {
        let u = c as u32;
        if c == '\\' {
            out.push_str("\\\\");
        } else if !hidden(c) {
            out.push(c);
        } else if u < 0x100 {
            out.push_str(&format!("\\x{u:02x}"));
        } else {
            out.push_str(&format!("\\u{{{u:04x}}}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_characters_are_written_out_and_plain_text_is_left_alone() {
        assert_eq!(written_out("cargo build\n\tdone"), "cargo build\n\tdone");
        assert_eq!(written_out(r"C:\dir"), r"C:\dir");
        assert_eq!(written_out("rm -rf \u{202e}fdp.exe"), "rm -rf \\u{202e}fdp.exe");
        assert_eq!(written_out("a\u{1b}[2Jb\\x"), "a\\x1b[2Jb\\\\x");
        assert_eq!(written_out("zero\u{200b}width"), "zero\\u{200b}width");
        assert_eq!(written_out("tag\u{e0041}"), "tag\\u{e0041}");
        assert!(has_hidden("\u{feff}x") && !has_hidden("plain, ünïcode and 日本語"));
    }
}
