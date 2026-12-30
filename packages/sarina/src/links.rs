//! The text of a note as the window shows it: which lines are headings, and where the `[[links]]` stand.

/// A part of a line.
#[derive(Debug, PartialEq)]
pub enum Piece<'a> {
    Text(&'a str),
    /// `[[to#heading|shown]]`: what is shown, and the name it means, without its heading
    Link {
        shown: &'a str,
        to: &'a str,
    },
}

/// A piece of the text that is drawn at once.
#[derive(Debug, PartialEq)]
pub enum Block<'a> {
    /// lines without anything special in them
    Plain(&'a str),
    /// a heading of the level 1 to 6, without its signs
    Heading(usize, Vec<Piece<'a>>),
    Line(Vec<Piece<'a>>),
}

/// The links of LINE and what stands between them. An empty link is no link.
pub fn pieces(line: &str) -> Vec<Piece<'_>> {
    let (mut out, mut from, mut at) = (Vec::new(), 0, 0);
    while let Some(open) = line[at..].find("[[").map(|i| at + i) {
        let Some(end) = line[open..].find("]]").map(|i| open + i) else { break };
        // (of `[[[a]]` the inner one is the link)
        let open = open + line[open..end].rfind("[[").unwrap_or(0);
        let inner = &line[open + 2..end];
        let (name, alias) = inner.split_once('|').map_or((inner, None), |(n, a)| (n, Some(a.trim())));
        let to = name.split('#').next().unwrap_or("").trim();
        at = end + 2;
        if to.is_empty() {
            continue;
        }
        if open > from {
            out.push(Piece::Text(&line[from..open]));
        }
        out.push(Piece::Link { shown: alias.filter(|a| !a.is_empty()).unwrap_or(name.trim()), to });
        from = at;
    }
    if from < line.len() {
        out.push(Piece::Text(&line[from..]));
    }
    out
}

fn heading(line: &str) -> Option<(usize, &str)> {
    let words = line.trim_start_matches('#');
    let level = line.len() - words.len();
    ((1..=6).contains(&level) && words.starts_with(' ') && !words.trim().is_empty()).then(|| (level, words.trim()))
}

/// TEXT in the pieces it is drawn in. What stands between two lines of ``` is shown as it is.
pub fn blocks(text: &str) -> Vec<Block<'_>> {
    let (mut out, mut from, mut at, mut code) = (Vec::new(), 0, 0, false);
    for whole in text.split_inclusive('\n') {
        let (start, line) = (at, whole.trim_end_matches(['\n', '\r']));
        at += whole.len();
        if line.trim_start().starts_with("```") {
            code = !code;
            continue;
        }
        let block = match heading(line) {
            _ if code => continue,
            Some((level, words)) => Block::Heading(level, pieces(words)),
            None => {
                let p = pieces(line);
                if !p.iter().any(|p| matches!(p, Piece::Link { .. })) {
                    continue;
                }
                Block::Line(p)
            }
        };
        plain(text, from, start, &mut out);
        out.push(block);
        from = at;
    }
    plain(text, from, text.len(), &mut out);
    out
}

/// What stands in TEXT between two special lines; the ends of its lines are not shown.
fn plain<'a>(text: &'a str, from: usize, to: usize, out: &mut Vec<Block<'a>>) {
    if from < to {
        let t = &text[from..to];
        out.push(Block::Plain(t.strip_suffix('\n').unwrap_or(t)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link<'a>(shown: &'a str, to: &'a str) -> Piece<'a> {
        Piece::Link { shown, to }
    }

    #[test]
    fn the_links_of_a_line_are_found_with_heading_and_alias() {
        use Piece::Text;
        assert_eq!(pieces("a [[B]] c"), [Text("a "), link("B", "B"), Text(" c")]);
        assert_eq!(pieces("[[Guides/B#Part one| the guide ]]"), [link("the guide", "Guides/B")]);
        assert_eq!(pieces("[[B#Part]][[C|]]"), [link("B#Part", "B"), link("C", "C")]);
        assert_eq!(pieces("[[[x]] é"), [Text("["), link("x", "x"), Text(" é")]);
        // no links: open ones, empty ones, one that only names a heading
        for no in ["[[a", "a]]", "[[]]", "[[ |x]]", "[[#here]]", "[a](b.md)", "[ [a]]"] {
            assert_eq!(pieces(no), [Text(no)], "{no}");
        }
        assert_eq!(pieces("[[]] [[a]]"), [Text("[[]] "), link("a", "a")]);
        assert_eq!(pieces(""), []);
    }

    #[test]
    fn plain_lines_stay_together_and_code_stays_as_it_is() {
        let text = "one\ntwo\n\n## Next [[B]]\nthree\n- [[C]]\r\n```\n# no heading [[D]]\n```\nend\n";
        assert_eq!(
            blocks(text),
            [
                Block::Plain("one\ntwo\n"),
                Block::Heading(2, vec![Piece::Text("Next "), link("B", "B")]),
                Block::Plain("three"),
                Block::Line(vec![Piece::Text("- "), link("C", "C")]),
                Block::Plain("```\n# no heading [[D]]\n```\nend"),
            ]
        );
        assert_eq!(blocks("#tag\n####### seven\n#"), [Block::Plain("#tag\n####### seven\n#")]);
        assert_eq!(blocks(""), []);
    }
}
