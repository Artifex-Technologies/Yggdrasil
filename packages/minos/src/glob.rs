//! The file name patterns a program sends with a kind of file it wants to open, in the ways they are written: `*` is any run of
//! characters, `?` any one, `[a-f0]` one of these, `[!a-f0]` (or `[^a-f0]`) one that is none of these. Upper and lower case are
//! the same: GTK writes `*.[pP][nN][gG]` for `*.png`, others write one of the two.

/// One pattern, taken apart once: it is held against every file of a folder.
pub struct Glob(Vec<Piece>);

enum Piece {
    Run,
    Any,
    Char(char),
    Set { none: bool, of: Vec<(char, char)> },
}

fn same(a: char, b: char) -> bool {
    a == b || a.to_lowercase().eq(b.to_lowercase())
}

impl Piece {
    /// Whether it stands for this one character.
    fn is(&self, c: char) -> bool {
        match self {
            Piece::Run | Piece::Any => true,
            Piece::Char(p) => same(*p, c),
            Piece::Set { none, of } => {
                // ß has no single capital: it is only itself
                let lower = c.to_lowercase().next().filter(|_| c.to_lowercase().len() == 1).unwrap_or(c);
                let upper = c.to_uppercase().next().filter(|_| c.to_uppercase().len() == 1).unwrap_or(c);
                *none != of.iter().any(|(a, b)| [c, lower, upper].iter().any(|c| (a..=b).contains(&c)))
            }
        }
    }
}

/// The set that starts after a `[`, and how many characters it takes with its `]`; None when it has no end.
fn set(p: &[char]) -> Option<(Piece, usize)> {
    let none = matches!(p.first(), Some('!' | '^'));
    let first = none as usize;
    // a `]` in the first place belongs to the set
    let end = first + 1 + p.get(first + 1..)?.iter().position(|c| *c == ']')?;
    let (mut of, mut k) = (vec![], first);
    while k < end {
        let to = if k + 2 < end && p[k + 1] == '-' { k + 2 } else { k };
        of.push((p[k], p[to]));
        k = to + 1;
    }
    Some((Piece::Set { none, of }, end + 1))
}

impl Glob {
    pub fn new(pattern: &str) -> Glob {
        let p: Vec<char> = pattern.chars().collect();
        let (mut pieces, mut k) = (vec![], 0);
        while k < p.len() {
            let (piece, long) = match p[k] {
                '*' => (Piece::Run, 1),
                '?' => (Piece::Any, 1),
                // one without its end is an ordinary character
                '[' => set(&p[k + 1..]).map_or((Piece::Char('['), 1), |(s, n)| (s, n + 1)),
                c => (Piece::Char(c), 1),
            };
            pieces.push(piece);
            k += long;
        }
        Glob(pieces)
    }

    pub fn matches(&self, name: &str) -> bool {
        let n: Vec<char> = name.chars().collect();
        let (mut p, mut k) = (0, 0);
        // where the last `*` is, and how far the name is taken by it: only that one is ever tried again, so many of them cost
        // no more than one
        let mut run: Option<(usize, usize)> = None;
        while k < n.len() {
            match self.0.get(p) {
                Some(Piece::Run) => {
                    run = Some((p, k));
                    p += 1;
                }
                Some(piece) if piece.is(n[k]) => {
                    p += 1;
                    k += 1;
                }
                _ => {
                    let Some((at, taken)) = run else { return false };
                    run = Some((at, taken + 1));
                    p = at + 1;
                    k = taken + 1;
                }
            }
        }
        self.0[p..].iter().all(|piece| matches!(piece, Piece::Run))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn yes(pattern: &str, names: &[&str]) {
        names.iter().for_each(|n| assert!(Glob::new(pattern).matches(n), "{pattern} is {n}"));
    }

    fn no(pattern: &str, names: &[&str]) {
        names.iter().for_each(|n| assert!(!Glob::new(pattern).matches(n), "{pattern} is not {n}"));
    }

    #[test]
    fn stars_and_question_marks() {
        yes("*.png", &["a.png", "A.PNG", "a.b.Png", ".png"]);
        no("*.png", &["a.pn", "a.png ", "png", ""]);
        yes("*.tar.*", &["a.tar.gz", "a.tar.tar.", "x.TAR.zst"]);
        yes("readme*", &["README", "readme.txt"]);
        no("readme*", &["a readme"]);
        yes("a?c*", &["abc", "AäCd"]);
        no("a?c*", &["ac", "abbc"]);
        yes("*", &["", "a"]);
        no("", &["a"]);
    }

    #[test]
    fn a_set_is_one_character() {
        yes("*.[pP][nN][gG]", &["a.png", "A.PNG", "a.pNg"]);
        no("*.[pP][nN][gG]", &["a.pn", "a.pnng", "a.jpg"]);
        yes("*.[1-9]", &["ls.1", "ls.9"]);
        no("*.[1-9]", &["ls.0", "ls.10", "ls.-"]);
        yes("[a-cx-]", &["b", "X", "-"]);
        no("[a-cx-]", &["d", ""]);
        no("[c-a]", &["a", "b", "c"]);
        yes("*.anim[1-9j]", &["a.anim3", "a.animJ"]);
    }

    #[test]
    fn case_does_not_count_in_a_set_either() {
        yes("[a-f]", &["B"]);
        yes("[A-F]", &["b"]);
        no("[!a-f]", &["B", "b"]);
        no("[!A-F]", &["b"]);
        yes("[Ä]", &["ä"]);
        no("[S]", &["ß"]);
    }

    #[test]
    fn a_set_of_what_it_is_not() {
        for p in ["*.[!o]", "*.[^o]"] {
            yes(p, &["a.c", "a.!", "a.^"]);
            no(p, &["a.o", "a.O", "a."]);
        }
        yes("[a!]", &["!", "a"]);
    }

    #[test]
    fn brackets_as_ordinary_characters() {
        yes("a[b", &["a[b", "A[B"]);
        yes("[", &["["]);
        yes("*[!", &["x[!"]);
        yes("[]", &["[]"]);
        yes("[]a]", &["]", "A"]);
        no("[]a]", &["[]a]", "b"]);
        yes("[!]a]", &["b", "["]);
        no("[!]a]", &["]", "a"]);
        yes("a]", &["a]"]);
    }

    #[test]
    fn many_stars_end_soon() {
        let (pattern, name) = ("*a".repeat(200) + "b", "a".repeat(4000));
        let t = std::time::Instant::now();
        no(&pattern, &[&name]);
        yes(&"*a".repeat(200), &[&name]);
        assert!(t.elapsed().as_secs() < 5, "{:?}", t.elapsed());
    }
}
