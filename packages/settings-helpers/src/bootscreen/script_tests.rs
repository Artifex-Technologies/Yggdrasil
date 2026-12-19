//! The picture theme's script (`PICTURE_SCRIPT`, YGG-492): a password prompt, its bullets, a question and a message stay on
//! the screen. In Plymouth's script language a name first set inside a function belongs to that call: the engine looks a name
//! up in the call's own names, then in `this`, then in the globals, and otherwise makes a new name of the call's own
//! (src/plugins/splash/script/script-execute.c, script_evaluate_var). Those names go when the call returns, and a sprite
//! nothing holds any more leaves the screen (script-lib-sprite.c, sprite_free). A sprite a callback makes must therefore be
//! kept under `global.`, returned, or handed to such a name. `this.` keeps nothing either: Plymouth calls a callback with no
//! object, so a member set there goes with the call (script.c, script_state_init_sub). And a function that sets a name the
//! top level set (`s`, the picture's sprite; a function's own name) sets the global one, so the picture's functions set
//! none. Labyrinth's rain theme has the same rule in its own test. Nor does a function set without `global.` a name a
//! function keeps under it: once that global exists, the bare name is it.
//!
//! The script is read here as Plymouth's scanner reads it (script-scan.c): comments (`#`, `//`, nested `/* */`) and strings
//! are not code. The checker is tried on small scripts first, so the theme's tests cannot pass by reading nothing.

use std::collections::{BTreeMap, BTreeSet};

use super::*;
use crate::testutil::TempDir;

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Name(String),
    Num(String),
    Str(String),
    Sym(String),
}

impl Tok {
    fn is(&self, sym: &str) -> bool {
        matches!(self, Tok::Sym(s) if s == sym)
    }

    fn name(&self) -> Option<&str> {
        match self {
            Tok::Name(n) => Some(n),
            _ => None,
        }
    }

    fn text(&self) -> String {
        match self {
            Tok::Name(s) | Tok::Num(s) | Tok::Sym(s) => s.clone(),
            Tok::Str(s) => format!("{s:?}"),
        }
    }
}

/// The two-character operators Plymouth's parser takes from two symbols with nothing between them (script-parse.c).
const OPS: [&str; 14] = ["==", "!=", "<=", ">=", "&&", "||", "++", "--", "+=", "-=", "*=", "/=", "%=", "|="];
const ASSIGN: [&str; 7] = ["=", "+=", "-=", "*=", "/=", "%=", "|="];

/// The script's tokens, as script-scan.c makes them; comments are dropped.
fn scan(text: &str) -> Vec<Tok> {
    let c: Vec<char> = text.chars().collect();
    let (mut out, mut i) = (Vec::new(), 0);
    while i < c.len() {
        let (ch, next) = (c[i], c.get(i + 1).copied());
        if matches!(ch, ' ' | '\n' | '\t') {
            i += 1;
        } else if ch == '#' || (ch == '/' && next == Some('/')) {
            while i < c.len() && c[i] != '\n' {
                i += 1;
            }
        } else if ch == '/' && next == Some('*') {
            let mut depth = 0;
            loop {
                assert!(i + 1 < c.len(), "a comment runs to the end of the script");
                if c[i] == '/' && c[i + 1] == '*' {
                    depth += 1;
                    i += 2;
                } else if c[i] == '*' && c[i + 1] == '/' {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
        } else if ch == '"' {
            let mut s = String::new();
            i += 1;
            loop {
                let k = *c.get(i).expect("a string runs to the end of the script");
                assert_ne!(k, '\n', "a string runs past the end of its line");
                i += 1;
                match k {
                    '"' => break,
                    '\\' => {
                        let e = *c.get(i).expect("a string runs to the end of the script");
                        s.push(if e == 'n' { '\n' } else { e });
                        i += 1;
                    }
                    _ => s.push(k),
                }
            }
            out.push(Tok::Str(s));
        } else if ch.is_ascii_alphabetic() || ch == '_' {
            let start = i;
            while i < c.len() && (c[i].is_ascii_alphanumeric() || c[i] == '_') {
                i += 1;
            }
            out.push(Tok::Name(c[start..i].iter().collect()));
        } else if ch.is_ascii_digit() {
            let start = i;
            while i < c.len() && (c[i].is_ascii_digit() || c[i] == '.') {
                i += 1;
            }
            out.push(Tok::Num(c[start..i].iter().collect()));
        } else {
            let two: String = c[i..(i + 2).min(c.len())].iter().collect();
            let op = if OPS.contains(&two.as_str()) { two } else { ch.to_string() };
            i += op.chars().count();
            out.push(Tok::Sym(op));
        }
    }
    out
}

/// Where the expression starting at `start` ends: the first `;` outside brackets, or the bracket that closes around it.
fn expr_end(toks: &[Tok], start: usize) -> usize {
    let mut depth = 0;
    for (i, t) in toks.iter().enumerate().skip(start) {
        if t.is("(") || t.is("[") || t.is("{") {
            depth += 1;
        } else if t.is(")") || t.is("]") || t.is("}") {
            if depth == 0 {
                return i;
            }
            depth -= 1;
        } else if t.is(";") && depth == 0 {
            return i;
        }
    }
    toks.len()
}

/// The index just after the bracket that closes the one at `open`.
fn closing(toks: &[Tok], open: usize) -> usize {
    let o = toks[open].text();
    let c = match o.as_str() {
        "(" => ")",
        "[" => "]",
        _ => "}",
    };
    let mut depth = 0;
    for (i, t) in toks.iter().enumerate().skip(open) {
        if t.is(&o) {
            depth += 1;
        } else if t.is(c) {
            depth -= 1;
            if depth == 0 {
                return i + 1;
            }
        }
    }
    panic!("no closing {c} for the {o} at token {open}")
}

/// One assignment: `prefix.first rest OP rhs`, the prefix being global, local, this or none.
#[derive(Debug)]
struct Assign {
    prefix: Option<String>,
    first: String,
    rest: String,
    /// the target as written (prefix, first name, members and indexes)
    target: Vec<Tok>,
    rhs: Vec<Tok>,
}

impl Assign {
    fn place(&self) -> String {
        format!("{}{}{}", self.prefix.as_ref().map(|p| format!("{p}.")).unwrap_or_default(), self.first, self.rest)
    }
}

fn assignments(toks: &[Tok]) -> Vec<Assign> {
    let mut out = Vec::new();
    for (k, t) in toks.iter().enumerate() {
        if !ASSIGN.iter().any(|op| t.is(op)) {
            continue;
        }
        // the target: the chain of names, members and indexes just before the operator, back to a name with no "." before it
        let (mut j, mut parts) = (k, Vec::new());
        let first = loop {
            if j == 0 {
                break None;
            }
            if toks[j - 1].is("]") {
                let open = (0..j - 1).rev().find(|&m| toks[m].is("[") && closing(toks, m) == j).expect("an index with no [");
                parts.push(format!("[{}]", toks[open + 1..j - 1].iter().map(Tok::text).collect::<String>()));
                j = open;
            } else if let Some(n) = toks[j - 1].name() {
                if j >= 2 && toks[j - 2].is(".") {
                    parts.push(format!(".{n}"));
                    j -= 2;
                } else {
                    j -= 1;
                    break Some(n.to_string());
                }
            } else {
                break None;
            }
        };
        let Some(mut first) = first else { continue };
        parts.reverse();
        let mut prefix = None;
        if ["global", "local", "this"].contains(&first.as_str()) && parts.first().is_some_and(|p| p.starts_with('.')) {
            prefix = Some(first);
            first = parts.remove(0)[1..].to_string();
        }
        out.push(Assign {
            prefix,
            first,
            rest: parts.concat(),
            target: toks[j..k].to_vec(),
            rhs: toks[k + 1..expr_end(toks, k + 1)].to_vec(),
        });
    }
    out
}

/// Whether `toks` calls `f` (a function's name, not a method: no "." before it).
fn calls(toks: &[Tok], f: &str) -> bool {
    (0..toks.len()).any(|p| toks[p].name() == Some(f) && toks.get(p + 1).is_some_and(|t| t.is("(")) && (p == 0 || !toks[p - 1].is(".")))
}

struct Function {
    params: Vec<String>,
    body: Vec<Tok>,
}

impl Function {
    /// The expressions its `return` statements give back.
    fn returns(&self) -> Vec<&[Tok]> {
        let b = &self.body;
        (0..b.len()).filter(|&p| b[p].name() == Some("return")).map(|p| &b[p + 1..expr_end(b, p + 1)]).collect()
    }
}

/// The parts of a theme script the tests read: its named functions, its top level, the callbacks it hands to Plymouth.
struct Script {
    functions: BTreeMap<String, Function>,
    top: Vec<Tok>,
    /// the names the top level sets, its functions' among them: the globals
    top_names: BTreeSet<String>,
    /// Plymouth.Set<callback>Function(<function>)
    callbacks: BTreeMap<String, String>,
    /// Sprite and every function of the script that returns a sprite it made, or a name it keeps sprites under
    makers: BTreeSet<String>,
}

impl Script {
    fn new(text: &str) -> Script {
        let toks = scan(text);
        let (mut functions, mut top, mut i) = (BTreeMap::new(), Vec::new(), 0);
        while i < toks.len() {
            if toks[i].name() != Some("fun") {
                top.push(toks[i].clone());
                i += 1;
                continue;
            }
            let name = toks.get(i + 1).and_then(Tok::name).expect("a function with no name: the checker reads named ones only");
            assert!(toks[i + 2].is("("), "fun {name} has no parameter list");
            let params_end = closing(&toks, i + 2);
            let params = toks[i + 3..params_end - 1].iter().filter_map(|t| t.name().map(str::to_string)).collect();
            assert!(toks[params_end].is("{"), "fun {name} has no body");
            let end = closing(&toks, params_end);
            functions.insert(name.to_string(), Function { params, body: toks[params_end + 1..end - 1].to_vec() });
            i = end;
        }
        let mut top_names: BTreeSet<String> =
            assignments(&top).into_iter().filter(|a| a.prefix.as_deref() != Some("this")).map(|a| a.first).collect();
        top_names.extend(functions.keys().cloned());
        let mut callbacks = BTreeMap::new();
        for w in top.windows(6) {
            if let (Some("Plymouth"), Some(set), Some(f)) = (w[0].name(), w[2].name(), w[4].name()) {
                if w[1].is(".") && w[3].is("(") && w[5].is(")") {
                    if let Some(cb) = set.strip_prefix("Set").and_then(|s| s.strip_suffix("Function")) {
                        callbacks.insert(cb.to_string(), f.to_string());
                    }
                }
            }
        }
        let mut s = Script { functions, top, top_names, callbacks, makers: BTreeSet::from(["Sprite".to_string()]) };
        // a function that gives back a sprite it made (or the name it keeps sprites under) makes sprites too, through any depth
        loop {
            let more: Vec<String> = s
                .functions
                .iter()
                .filter(|(name, f)| {
                    let held: BTreeSet<String> = assignments(&f.body)
                        .into_iter()
                        .filter(|a| a.prefix.as_deref() != Some("global") && s.makes_sprite(&a.rhs))
                        .map(|a| a.first)
                        .collect();
                    !s.makers.contains(*name)
                        && f.returns().iter().any(|e| s.makes_sprite(e) || matches!(e, [Tok::Name(n)] if held.contains(n)))
                })
                .map(|(name, _)| name.clone())
                .collect();
            if more.is_empty() {
                return s;
            }
            s.makers.extend(more);
        }
    }

    fn makes_sprite(&self, toks: &[Tok]) -> bool {
        self.makers.iter().any(|m| calls(toks, m))
    }

    /// A global place: `global.` or a name the top level set (written there without a prefix).
    fn global(&self, a: &Assign) -> bool {
        a.prefix.as_deref() == Some("global") || (a.prefix.is_none() && self.top_names.contains(&a.first))
    }

    /// Each sprite a function makes and keeps only under a name of its own call, as (function, place).
    fn lost_sprites(&self) -> Vec<(String, String)> {
        let mut lost = Vec::new();
        for (name, f) in &self.functions {
            let all = assignments(&f.body);
            for a in all.iter().filter(|a| self.makes_sprite(&a.rhs)) {
                if self.global(a) || (a.prefix.is_none() && f.params.contains(&a.first)) {
                    continue;
                }
                // a name of the call's own is kept when the function returns it or hands it to a global place
                let own = [Tok::Name(a.first.clone())];
                let kept = f.returns().contains(&&own[..]) || all.iter().any(|b| self.global(b) && b.rhs == own);
                if !kept {
                    lost.push((name.clone(), a.place()));
                }
            }
        }
        lost
    }

    /// Each name of the top level a function sets without `global.` (a parameter of the same name is the call's own).
    fn top_names_set_in_functions(&self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for (name, f) in &self.functions {
            for a in assignments(&f.body) {
                if a.prefix.is_none() && self.top_names.contains(&a.first) && !f.params.contains(&a.first) {
                    out.push((name.clone(), a.first));
                }
            }
        }
        out
    }

    /// Each name a function keeps under `global.` that a function sets without it (a parameter of the same name is the
    /// call's own). Once the global exists the bare name is it, so from then on such a function writes into what was kept.
    fn kept_globals_set_bare(&self) -> Vec<(String, String)> {
        let kept: BTreeSet<String> = self
            .functions
            .values()
            .flat_map(|f| assignments(&f.body))
            .filter(|a| a.prefix.as_deref() == Some("global"))
            .map(|a| a.first)
            .collect();
        let mut out = Vec::new();
        for (name, f) in &self.functions {
            for a in assignments(&f.body) {
                if a.prefix.is_none() && kept.contains(&a.first) && !f.params.contains(&a.first) {
                    out.push((name.clone(), a.first));
                }
            }
        }
        out
    }

    /// `name` and the script's functions it calls, through any depth.
    fn reach(&self, name: &str, seen: &mut BTreeSet<String>) {
        let Some(f) = self.functions.get(name) else { return };
        if seen.insert(name.to_string()) {
            for other in self.functions.keys() {
                if calls(&f.body, other) {
                    self.reach(other, seen);
                }
            }
        }
    }

    /// The assignments a callback, and what it calls, makes to global places.
    fn global_assignments(&self, callback: &str) -> Vec<Assign> {
        let mut seen = BTreeSet::new();
        self.reach(&self.callbacks[callback], &mut seen);
        seen.iter().flat_map(|f| assignments(&self.functions[f].body)).filter(|a| self.global(a)).collect()
    }

    /// The global places where a callback (and what it calls) keeps the sprites it makes, as global.NAME.REST.
    fn kept_sprites(&self, callback: &str) -> BTreeSet<String> {
        let all = self.global_assignments(callback);
        all.iter().filter(|a| self.makes_sprite(&a.rhs)).map(|a| format!("global.{}{}", a.first, a.rest)).collect()
    }

    /// The global places a callback (and what it calls) sets to NULL.
    fn cleared(&self, callback: &str) -> BTreeSet<String> {
        let null = [Tok::Name("NULL".into())];
        self.global_assignments(callback).iter().filter(|a| a.rhs == null).map(|a| format!("global.{}{}", a.first, a.rest)).collect()
    }

    /// The function a callback names: the message one may be set as Message too (script-lib-plymouth.script).
    fn callback(&self, cb: &str) -> &Function {
        let cb = if cb == "DisplayMessage" && !self.callbacks.contains_key(cb) { "Message" } else { cb };
        &self.functions[self.callbacks.get(cb).unwrap_or_else(|| panic!("no Plymouth.Set{cb}Function"))]
    }

    fn message_callback(&self) -> &str {
        if self.callbacks.contains_key("DisplayMessage") {
            "DisplayMessage"
        } else {
            "Message"
        }
    }
}

// ---- the checker, on small scripts

fn lost(text: &str) -> Vec<(String, String)> {
    Script::new(text).lost_sprites()
}

fn pairs(v: &[(&str, &str)]) -> Vec<(String, String)> {
    v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
}

#[test]
fn a_sprite_kept_under_a_name_of_the_call_is_lost() {
    // Labyrinth's rain theme before LAB-168: question.sprite inside the callback, no top-level name and no global.
    assert_eq!(lost("fun ask (p, b) {\n  question.sprite = Sprite(Image.Text(p));\n}\n"), pairs(&[("ask", "question.sprite")]));
    assert_eq!(lost("fun ask () { s = Sprite(); }"), pairs(&[("ask", "s")]));
    assert_eq!(lost("fun ask () { local.s = Sprite(); }"), pairs(&[("ask", "local.s")]));
    assert_eq!(lost("fun ask () { this.s = Sprite(); }"), pairs(&[("ask", "this.s")]));
    assert_eq!(lost("fun mk () { sp = Sprite(); return sp; }\nfun ask () { m[0].sprite = mk(); }"), pairs(&[("ask", "m[0].sprite")]));
    // a function that keeps its sprites under a name and returns it makes sprites too: what it gives back must be kept
    assert_eq!(lost("fun mk () { l.edge[0] = Sprite(); l.text = Sprite(); return l; }\nfun ask () { x = mk(); }"), pairs(&[("ask", "x")]));
    assert_eq!(
        lost("fun mk () { l.text = Sprite(); }\nfun ask () { global.x = mk(); }"),
        pairs(&[("mk", "l.text")]),
        "nothing returned: the sprite goes with mk's call"
    );
}

#[test]
fn global_top_level_returned_and_handed_on_sprites_are_kept() {
    assert_eq!(lost("fun ask () { global.question.sprite = Sprite(); }"), pairs(&[]));
    assert_eq!(lost("question.sprite = NULL;\nfun ask () { question.sprite = Sprite(); }"), pairs(&[]));
    assert_eq!(lost("fun mk () { sp = Sprite(); return sp; }\nfun ask () { global.a = mk(); }"), pairs(&[]));
    assert_eq!(lost("fun mk () { l.edge[0] = Sprite(); return l; }\nfun ask () { global.a = mk(); }"), pairs(&[]));
    // Plymouth's stock script theme's dialog: locals filled, then kept as global.dialog
    assert_eq!(lost("fun setup () { local.box; box.sprite = Sprite(); global.dialog.box = box; }"), pairs(&[]));
    assert_eq!(lost("fun ask (o) { o.sprite = Sprite(); }"), pairs(&[]));
}

#[test]
fn comments_and_strings_are_not_code() {
    assert_eq!(lost("fun ask () {\n  # question.sprite = Sprite();\n  /* a = Sprite(); /* b = Sprite(); */ c = Sprite(); */ t = \"b = Sprite();\";\n}"), pairs(&[]));
    assert_eq!(lost("fun ask () {\n  // a = Sprite();\n  if (a == Sprite()) global.b = 1;\n}"), pairs(&[]));
}

#[test]
fn a_function_that_sets_a_top_level_name_is_found() {
    let s = Script::new("s = Sprite(pic);\nfun hide () { s = NULL; }\nfun f (s) { s = 1; }\nfun g () { global.s = 2; local.s = 3; }");
    assert_eq!(s.top_names_set_in_functions(), pairs(&[("hide", "s")]), "a parameter and an explicit global. or local. are not");
    let s = Script::new("fun message (t) { x = 1; }\nfun other () { message = 2; }");
    assert_eq!(s.top_names_set_in_functions(), pairs(&[("other", "message")]), "a function's name is a global");
}

#[test]
fn a_function_that_sets_a_name_kept_under_global_without_it_is_found() {
    // the line maker's own hash named as the place a callback keeps a line in: once that place is set, it is that place
    let s = Script::new(
        "fun line (t) { answer.text = Sprite(Image.Text(t)); return answer; }\nfun ask (p, b) { global.answer = line(p); }\n\
         fun f (answer) { answer = 1; }\nfun g () { local.answer = 2; }",
    );
    assert_eq!(s.kept_globals_set_bare(), pairs(&[("line", "answer")]), "a parameter and an explicit local. are not");
}

#[test]
fn the_checker_reads_callbacks_and_what_they_keep_and_clear() {
    let s = Script::new(
        "fun line (t) { return Sprite(Image.Text(t)); }\nfun ask (p, b) { global.q = line(p); }\nPlymouth.SetDisplayPasswordFunction(ask);\n\
         fun normal () { global.q = NULL; }\nPlymouth.SetDisplayNormalFunction (normal) ;",
    );
    assert_eq!(s.callbacks, BTreeMap::from([("DisplayPassword".into(), "ask".into()), ("DisplayNormal".into(), "normal".into())]));
    assert!(s.makers.contains("line"));
    assert_eq!(s.kept_sprites("DisplayPassword"), BTreeSet::from(["global.q".to_string()]));
    assert_eq!(s.cleared("DisplayNormal"), BTreeSet::from(["global.q".to_string()]));
}

// ---- the picture theme

/// The script `bootscreen set picture` writes, read from the theme it makes.
fn written() -> Script {
    let d = TempDir::new();
    let p = Paths {
        themes: d.p("themes"),
        integrations: d.p("int"),
        dropin: d.p("dropin.conf"),
        nvidia_dropin: d.p("nvidia.conf"),
        grub_default: d.p("grub"),
        root: d.p("root"),
    };
    let png = d.p("a.png");
    image::RgbImage::new(8, 8).save(&png).unwrap();
    make_picture_theme(&p, &png).unwrap();
    let dir = d.0.join("themes/yggdrasil-picture");
    let theme = std::fs::read_to_string(dir.join("yggdrasil-picture.plymouth")).unwrap();
    assert!(theme.contains("\nModuleName=script\n"), "{theme}");
    assert!(theme.contains(&format!("\nScriptFile={}/yggdrasil-picture.script\n", dir.display())), "{theme}");
    let text = std::fs::read_to_string(dir.join("yggdrasil-picture.script")).unwrap();
    assert_eq!(text, PICTURE_SCRIPT);
    Script::new(&text)
}

#[test]
fn the_picture_theme_hands_plymouth_a_function_for_each_prompt_and_message() {
    let s = written();
    for want in ["DisplayPassword", "DisplayQuestion", "DisplayNormal", "HideMessage"] {
        assert!(s.callbacks.contains_key(want), "no Plymouth.Set{want}Function");
    }
    assert!(s.callbacks.contains_key("DisplayMessage") || s.callbacks.contains_key("Message"), "a message function");
    for (cb, f) in &s.callbacks {
        assert!(s.functions.contains_key(f), "Plymouth.Set{cb}Function({f}): no such function");
    }
    // DisplayPrompt gets what was typed, a password too (src/daemon/plymouthd-interaction.c,
    // plymouthd_interaction_update_display, with is_secret); the theme draws bullets from DisplayPassword's count instead
    assert!(!s.callbacks.contains_key("DisplayPrompt"), "the theme must never be handed the typed password");
    // the picture is still drawn: one sprite at the top level, and no refresh function (nothing runs on every frame)
    assert_eq!(assignments(&s.top).iter().filter(|a| s.makes_sprite(&a.rhs)).map(Assign::place).collect::<Vec<_>>(), ["s"]);
    assert!(!s.callbacks.contains_key("Refresh"));
}

#[test]
fn the_picture_theme_keeps_every_sprite_it_makes() {
    let s = written();
    assert!(s.makers.contains("text_line"), "the line maker: {:?}", s.makers);
    assert_eq!(s.lost_sprites(), pairs(&[]));
}

#[test]
fn the_picture_themes_functions_set_no_name_of_the_top_level() {
    // `s` is the picture's sprite: a callback that set it would take the picture off the screen
    let s = written();
    assert!(s.top_names.contains("s") && s.top_names.contains("message"), "{:?}", s.top_names);
    assert_eq!(s.top_names_set_in_functions(), pairs(&[]));
    // and the global places the callbacks fill are their own
    for f in s.functions.values() {
        for a in assignments(&f.body).iter().filter(|a| a.prefix.as_deref() == Some("global")) {
            assert!(!s.top_names.contains(&a.first), "{} is a name of the top level", a.place());
        }
    }
}

#[test]
fn the_picture_themes_functions_set_what_they_keep_under_global_only_through_it() {
    // text_line's own hash named `answer` would be global.answer once that is set: the prompt's line would be written into
    // the answer's, and the prompt would leave the screen at the first key
    assert_eq!(written().kept_globals_set_bare(), pairs(&[]));
}

#[test]
fn the_prompt_stays_until_plymouth_goes_back_to_normal() {
    let s = written();
    let shown: BTreeSet<String> = s.kept_sprites("DisplayPassword").union(&s.kept_sprites("DisplayQuestion")).cloned().collect();
    assert_eq!(shown, BTreeSet::from(["global.question".to_string(), "global.answer".to_string()]));
    assert!(shown.is_subset(&s.cleared("DisplayNormal")), "back to normal takes the prompt away");
}

/// `for (I = 0; I < BULLETS; I++) STARS += "*";` (its body in braces or not) at `p`: where the statement ends, and STARS.
fn bullet_loop(b: &[Tok], p: usize, bullets: &str) -> Option<(usize, String)> {
    let w = &b[p..];
    let n = |k: usize, want: &str| w.get(k).and_then(Tok::name) == Some(want);
    let i = w.get(2)?.name()?;
    let k = if w.get(13)?.is("{") { 14 } else { 13 };
    let head = n(0, "for")
        && w[1].is("(")
        && w[3].is("=")
        && w[4] == Tok::Num("0".into())
        && w[5].is(";")
        && n(6, i)
        && w[7].is("<")
        && n(8, bullets)
        && w[9].is(";")
        && n(10, i)
        && w[11].is("++")
        && w[12].is(")");
    let stars = w.get(k)?.name()?;
    let body = w.get(k + 1)?.is("+=") && w.get(k + 2)? == &Tok::Str("*".into()) && w.get(k + 3)?.is(";");
    (head && body).then(|| (p + k + 4, stars.to_string()))
}

#[test]
fn a_password_shows_one_bullet_per_typed_key() {
    // the answer line starts empty, gets one "*" for each key Plymouth counts, and is handed on to be drawn
    let s = written();
    let f = s.callback("DisplayPassword");
    let (bullets, b) = (&f.params[1], &f.body);
    let (start, (end, stars)) =
        (0..b.len()).find_map(|p| Some((p, bullet_loop(b, p, bullets)?))).expect("a loop adds one \"*\" per bullet");
    let empty = assignments(&b[..start]).into_iter().any(|a| a.prefix.is_none() && a.first == stars && a.rhs == [Tok::Str(String::new())]);
    assert!(empty, "the bullets start from none");
    let handed = (end..b.len()).any(|p| {
        b[p].name().is_some()
            && b.get(p + 1).is_some_and(|t| t.is("("))
            && b[p + 2..closing(b, p + 1) - 1].contains(&Tok::Name(stars.clone()))
    });
    assert!(handed, "the bullets are handed on to be drawn");
}

#[test]
fn a_message_replaces_the_last_and_goes_when_hidden() {
    let s = written();
    let shown = s.kept_sprites(s.message_callback());
    assert_eq!(shown.len(), 1, "one place, so a new message replaces the last: {shown:?}");
    assert!(shown.is_subset(&s.cleared("HideMessage")));
}

#[test]
fn hiding_a_message_takes_away_only_that_one() {
    // plymouthd hides one text at a time (plymouthd-messages.c, plymouthd_messages_hide), so the hide callback compares it
    // with the text on the screen
    let s = written();
    let m = s.callback("DisplayMessage");
    let text = Tok::Name(m.params[0].clone());
    let kept: Vec<Assign> = assignments(&m.body).into_iter().filter(|a| s.global(a) && a.rhs == [text.clone()]).collect();
    assert_eq!(kept.len(), 1, "the message callback keeps the text it shows in one global place");
    let h = s.callback("HideMessage");
    let hidden = Tok::Name(h.params[0].clone());
    let place = &kept[0].target;
    // if (PLACE == TEXT) or if (TEXT == PLACE)
    let eq = Tok::Sym("==".into());
    let orders = [[place.clone(), vec![eq.clone(), hidden.clone()]].concat(), [vec![hidden.clone(), eq], place.clone()].concat()];
    let compares = (0..h.body.len()).any(|p| {
        let w = &h.body[p..];
        orders.iter().any(|o| {
            w.len() > o.len() + 2 && w[0].name() == Some("if") && w[1].is("(") && w[2..o.len() + 2] == o[..] && w[o.len() + 2].is(")")
        })
    });
    assert!(compares, "the hide callback compares the text with the one shown");
}
