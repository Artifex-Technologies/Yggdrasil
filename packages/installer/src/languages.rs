//! The languages the system can set up (glibc's list), each by its own name and country ("Kiswahili (Kenya)"), and the search
//! for one (YGG-287). The names are glibc's too: its locale files give each language's name in the language itself, and in
//! English, which is searched as well.

use std::collections::HashMap;
use std::path::Path;

use yggdrasil_tzpicker::catalog::norm;

/// The common ones, first in the list and in this order, with the names shown for them.
const COMMON: [(&str, &str); 16] = [
    ("en_US.UTF-8", "English (United States)"),
    ("en_GB.UTF-8", "English (United Kingdom)"),
    ("en_CA.UTF-8", "English (Canada)"),
    ("en_AU.UTF-8", "English (Australia)"),
    ("de_DE.UTF-8", "Deutsch"),
    ("fr_FR.UTF-8", "Français"),
    ("es_ES.UTF-8", "Español (España)"),
    ("es_MX.UTF-8", "Español (México)"),
    ("it_IT.UTF-8", "Italiano"),
    ("nl_NL.UTF-8", "Nederlands"),
    ("pt_BR.UTF-8", "Português (Brasil)"),
    ("pt_PT.UTF-8", "Português (Portugal)"),
    ("sv_SE.UTF-8", "Svenska"),
    ("pl_PL.UTF-8", "Polski"),
    ("ja_JP.UTF-8", "日本語"),
    ("zh_CN.UTF-8", "中文 (简体)"),
];

/// The languages in the order of the list, by their codes ("pt_BR.UTF-8").
#[derive(Default)]
pub struct Languages {
    pub codes: Vec<String>,
    /// What each is called, and what a search looks through (its names and its code, as `norm` writes them).
    names: HashMap<String, (String, String)>,
}

impl Languages {
    /// Those of this system (`/usr/share/i18n`).
    pub fn system() -> Languages {
        Languages::read(Path::new("/usr/share/i18n"))
    }

    /// Those `folder` has: SUPPORTED lists them, `locales/` has a file for each. Without the list, English (United States).
    pub fn read(folder: &Path) -> Languages {
        let list = std::fs::read_to_string(folder.join("SUPPORTED")).unwrap_or_default();
        let mut all: Vec<&str> =
            list.lines().filter_map(|l| l.split_whitespace().next()).filter(|c| c.ends_with(".UTF-8") && *c != "C.UTF-8").collect();
        if all.is_empty() {
            all = vec![COMMON[0].0];
        }
        let mut names = HashMap::new();
        for code in &all {
            let file = std::fs::read(folder.join("locales").join(code.trim_end_matches(".UTF-8"))).unwrap_or_default();
            let said = Said::read(&String::from_utf8_lossy(&file));
            let common = COMMON.iter().find(|(c, _)| c == code).map(|(_, n)| n.to_string());
            if let Some(name) = common.or_else(|| said.name()) {
                let words = norm(&[name.as_str(), &said.language, &said.territory, code].join(" "));
                names.insert(code.to_string(), (name, words));
            }
        }
        let mut codes: Vec<String> = COMMON.iter().map(|(c, _)| c.to_string()).filter(|c| all.contains(&c.as_str())).collect();
        let mut rest: Vec<String> = all.iter().filter(|c| !COMMON.iter().any(|(k, _)| k == *c)).map(|c| c.to_string()).collect();
        // by name; one without a name goes by its code
        rest.sort_by_cached_key(|c| (names.get(c).map_or_else(|| norm(c), |(n, _)| norm(n)), c.clone()));
        codes.extend(rest);
        Languages { codes, names }
    }

    /// How a language shows in the list: its name and code, or its code alone.
    pub fn label(&self, code: &str) -> String {
        self.names.get(code).map_or_else(|| code.to_string(), |(name, _)| format!("{name}   ({code})"))
    }

    /// Those that have every word of `search` in their names or code, in the list's order; all of them for an empty search.
    pub fn found(&self, search: &str) -> Vec<String> {
        let search = norm(search);
        let has = |code: &String| {
            let words = self.names.get(code).map_or_else(|| norm(code), |(_, words)| words.clone());
            search.split_whitespace().all(|w| words.contains(w))
        };
        self.codes.iter().filter(|c| has(c)).cloned().collect()
    }
}

/// What a locale's file says of itself: the language and the country in the language, then both in English.
#[derive(Default)]
struct Said {
    lang_name: String,
    country_name: String,
    language: String,
    territory: String,
}

impl Said {
    fn read(file: &str) -> Said {
        let mut said = Said::default();
        for l in file.lines() {
            let Some((key, value)) = l.split_once(char::is_whitespace) else { continue };
            let to = match key {
                "lang_name" => &mut said.lang_name,
                "country_name" => &mut said.country_name,
                "language" => &mut said.language,
                "territory" => &mut said.territory,
                _ => continue,
            };
            // (a name written as <U0041> codes, as older files did, is no name to show)
            // (only what is in the quotation marks: a remark may come after them, as in uk_UA)
            let value = value.trim().trim_start_matches('"').split('"').next().unwrap_or_default();
            if !value.contains("<U") {
                *to = value.trim().to_string();
            }
        }
        said
    }

    /// "Português (Brasil)", from a capital as the common ones are; without a country the language alone.
    fn name(&self) -> Option<String> {
        let language = [&self.lang_name, &self.language].into_iter().find(|n| !n.is_empty())?;
        let mut letters = language.chars();
        let language: String = letters.next()?.to_uppercase().chain(letters).collect();
        let country = [&self.country_name, &self.territory].into_iter().find(|n| !n.is_empty());
        Some(country.map_or_else(|| language.clone(), |c| format!("{language} ({c})")))
    }
}

#[cfg(test)]
impl Languages {
    /// A list of codes without names.
    pub fn sample(codes: Vec<String>) -> Languages {
        Languages { codes, names: HashMap::new() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A system with a few languages of the kinds glibc has.
    fn few() -> Languages {
        let dir =
            std::env::temp_dir().join(format!("yggdrasil-installer-languages-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(dir.join("locales")).unwrap();
        let list = "C.UTF-8 UTF-8\nca_ES.UTF-8 UTF-8\nde_DE.UTF-8 UTF-8\nde_DE ISO-8859-1\nen_US.UTF-8 UTF-8\neo.UTF-8 UTF-8\n\
                    pt_AO.UTF-8 UTF-8\npt_BR.UTF-8 UTF-8\nsw_KE.UTF-8 UTF-8\nxx_XX.UTF-8 UTF-8\n";
        std::fs::write(dir.join("SUPPORTED"), list).unwrap();
        let file = |code: &str, text: &str| std::fs::write(dir.join("locales").join(code), text).unwrap();
        file("ca_ES", "language   \"Catalan\"\nterritory  \"Spain\"\ncountry_name \"Espanya\" % a remark\nlang_name    \"català\"\n");
        file("de_DE", "language   \"German\"\nterritory  \"Germany\"\ncountry_name \"Deutschland\"\nlang_name \"Deutsch\"\n");
        file("eo", "language   \"Esperanto\"\nterritory  \"\"\nlang_name    \"esperanto\"\n");
        file("pt_AO", "language \"Portuguese\"\nterritory \"Angola\"\nlang_name \"<U0070><U006F>\"\n");
        file("pt_BR", "language \"Brazilian Portuguese\"\nterritory \"Brazil\"\ncountry_name \"Brasil\"\nlang_name \"português\"\n");
        file("sw_KE", "language \"Swahili\"\nterritory \"Kenya\"\ncountry_name  \"Kenya\"\nlang_name     \"Kiswahili\"\n");
        let l = Languages::read(&dir);
        std::fs::remove_dir_all(&dir).unwrap();
        l
    }

    #[test]
    fn each_language_goes_by_its_own_name_the_common_ones_first() {
        let l = few();
        let shown: Vec<String> = l.codes.iter().map(|c| l.label(c)).collect();
        assert_eq!(
            shown,
            [
                "English (United States)   (en_US.UTF-8)",
                "Deutsch   (de_DE.UTF-8)",
                "Português (Brasil)   (pt_BR.UTF-8)",
                "Català (Espanya)   (ca_ES.UTF-8)",
                "Esperanto   (eo.UTF-8)",
                "Kiswahili (Kenya)   (sw_KE.UTF-8)",
                "Portuguese (Angola)   (pt_AO.UTF-8)",
                "xx_XX.UTF-8",
            ]
        );
        let none = Languages::read(Path::new("/nonexistent"));
        assert_eq!(none.codes, ["en_US.UTF-8"], "a system without the list");
        assert_eq!(none.label("en_US.UTF-8"), "English (United States)   (en_US.UTF-8)");
    }

    /// By its own name, without its accents too, by its English name, its country or its code.
    #[test]
    fn a_language_is_found_by_any_of_its_names() {
        let l = few();
        let found = |s: &str| l.found(s).join(" ");
        assert_eq!(found("portu"), "pt_BR.UTF-8 pt_AO.UTF-8");
        assert_eq!(found("portugues bra"), "pt_BR.UTF-8");
        assert_eq!(found("PORTUGUÊS"), "pt_BR.UTF-8 pt_AO.UTF-8");
        assert_eq!(found("german"), "de_DE.UTF-8");
        assert_eq!(found("swahili"), "sw_KE.UTF-8");
        assert_eq!(found("xx_XX"), "xx_XX.UTF-8");
        assert_eq!(found("klingon"), "");
        assert_eq!(l.found("  "), l.codes);
    }
}
