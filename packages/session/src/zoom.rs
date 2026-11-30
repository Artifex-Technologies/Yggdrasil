//! yggdrasil-zoom in|out|off: the magnifier, the compositor's zoom around the pointer (through yggdrasil-wm), in steps of half
//! a time, from 1 (off) to 8. Super+Alt+= zooms in, Super+Alt+- out, Super+Alt+0 turns it off (docs/ACCESSIBILITY.md).
//!
//! The steps are worked out as the script it replaced did with awk (a number read from the front of the text, nothing readable
//! being 0; one decimal, rounded as C's printf rounds).

const ME: &str = "yggdrasil-zoom";

pub fn main() {
    let a = std::env::args().nth(1).unwrap_or_default();
    if !matches!(a.as_str(), "in" | "out" | "off") {
        eprintln!("usage: {ME} in|out|off");
        std::process::exit(2);
    }
    let Some(d) = yggdrasil_wm::Desk::detect() else {
        eprintln!("{ME}: Yggdrasil's compositor is not running here");
        std::process::exit(1)
    };
    let cur = d.zoom().unwrap_or(1.0);
    d.set_zoom(next_factor(&cur.to_string(), &a).parse::<f32>().unwrap_or(1.0));
}

/// The next factor, as the script's awk program worked it out and printed it ("%.1f").
pub fn next_factor(cur: &str, action: &str) -> String {
    let c = awk_number(cur);
    // between 1 and 8 (not a number stays one, as in awk, where both comparisons are false)
    let n = match action {
        "in" => c + 0.5,
        "out" => c - 0.5,
        _ => 1.0,
    }
    .clamp(1.0, 8.0);
    if n.is_nan() {
        return if n.is_sign_negative() { "-nan".into() } else { "+nan".into() };
    }
    format!("{n:.1}")
}

/// A text as gawk reads it as a number: blanks at the front skipped, then the longest decimal number there (sign, digits, a
/// point, an exponent); 0 when there is none. Only the four-letter "+inf", "-inf", "+nan" and "-nan" are gawk's special values
/// (no hexadecimal, no bare "inf").
pub fn awk_number(s: &str) -> f64 {
    let t = s.trim_start_matches([' ', '\t', '\n', '\x0b', '\x0c', '\r']);
    if t.len() == 4 {
        match t.to_ascii_lowercase().as_str() {
            "+inf" => return f64::INFINITY,
            "-inf" => return f64::NEG_INFINITY,
            "+nan" => return f64::NAN,
            "-nan" => return -f64::NAN,
            _ => {}
        }
    }
    let b = t.as_bytes();
    let mut i = 0;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        i += 1;
    }
    let int = b[i..].iter().take_while(|c| c.is_ascii_digit()).count();
    i += int;
    let mut frac = 0;
    if i < b.len() && b[i] == b'.' {
        frac = b[i + 1..].iter().take_while(|c| c.is_ascii_digit()).count();
        if int + frac > 0 {
            i += 1 + frac;
        }
    }
    if int + frac == 0 {
        return 0.0;
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        let mut j = i + 1;
        if j < b.len() && (b[j] == b'+' || b[j] == b'-') {
            j += 1;
        }
        let digits = b[j..].iter().take_while(|c| c.is_ascii_digit()).count();
        if digits > 0 {
            i = j + digits;
        }
    }
    t[..i].parse().unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    // each answer is what gawk 5.4 printed for the same input (the script's awk program, run by hand)
    #[test]
    fn steps_and_rounding_as_awk() {
        for (c, a, want) in [
            ("1.000000", "in", "1.5"),
            ("1.25", "in", "1.8"),
            ("1.75", "in", "2.2"),
            ("1.75", "out", "1.2"),
            ("2.35", "in", "2.9"),
            ("1.05", "in", "1.6"),
            ("3.25", "out", "2.8"),
            ("7.75", "in", "8.0"),
            ("7.75", "out", "7.2"),
            ("8.0", "in", "8.0"),
            ("1", "out", "1.0"),
            ("5", "off", "1.0"),
            ("1e1", "in", "8.0"),
            (" 2.5x", "in", "3.0"),
            (".5", "in", "1.0"),
            ("abc", "in", "1.0"),
            ("0x10", "in", "1.0"),
            ("inf", "in", "1.0"),
            ("+inf", "out", "8.0"),
            ("-inf", "in", "1.0"),
            ("+nan", "in", "+nan"),
            ("-nan", "out", "-nan"),
        ] {
            assert_eq!(next_factor(c, a), want, "{c} {a}");
        }
    }
}
