//! The key slots of an encrypted partition that an install keeps (YGG-807): the one a new key file gets, and those of earlier installs'
//! key files, which nobody has any more once the old / is gone. The installer marks the slot of each key file it makes with a LUKS2 token of
//! its own (docs/CONTRACTS.md), since nothing else tells it for certain: systemd-cryptenroll makes a recovery key's slot the same way.

use crate::pyjson::{loads, Py};

/// The token's type.
const MARK: &str = "yggdrasil-keyfile";
/// A LUKS2 header has at most this many slots.
const SLOTS: usize = 32;
/// What another key file's slot and its mark take in the header's text, in bytes (410 with cryptsetup 2.8.9), and some more.
const ENTRY: u64 = 500;

/// The mark for `slot`, as `cryptsetup token import` reads it. `salt` is that of the key in it, which each new key has anew: a slot can get
/// another key under its old number (`cryptsetup luksChangeKey`) and keeps its tokens then.
pub fn mark(slot: &str, salt: &str) -> String {
    format!(r#"{{"type":"{MARK}","keyslots":["{slot}"],"salt":"{salt}"}}"#)
}

/// A mark of an earlier install: the token's number, and the slot it names (None: that slot is gone already).
#[derive(Debug, PartialEq)]
pub struct Marked {
    pub token: String,
    pub slot: Option<String>,
}

/// What `cryptsetup luksDump --dump-json-metadata` says of the slots and tokens; None when it cannot be read.
pub struct Header {
    /// number, and the salt of the key in it
    slots: Vec<(String, Option<String>)>,
    /// whether the part of the header that holds the keys has no room left (in one that was LUKS1 before it has 8 keys, not 32), or its
    /// text, which has the tokens too (`ENTRY`)
    full: bool,
    /// whether `cryptsetup reencrypt` has begun and not ended
    unfinished: bool,
    tokens: Vec<Token>,
}

struct Token {
    number: String,
    kind: String,
    /// the slots that it names
    slots: Vec<String>,
    salt: Option<String>,
}

impl Header {
    pub fn read(dump: &str) -> Option<Header> {
        // (as it is on the disk: what cryptsetup prints is spread over lines)
        let text: u64 = dump.chars().filter(|c| !c.is_ascii_whitespace()).map(|c| c.len_utf8() as u64).sum();
        let dump = loads(dump, 64).ok()?;
        let entries =
            |key: &str| Some(dump.at(key).as_dict()?.iter().map(|(k, v)| (k.to_string(), v.clone())).collect::<Vec<(String, Py)>>());
        let token = |(number, t): (String, Py)| {
            let named = t.at("keyslots").as_list()?.iter().map(|s| s.as_str().map(str::to_string)).collect::<Option<Vec<_>>>()?;
            let salt = t.at("salt").as_str().map(str::to_string);
            Some(Token { number, kind: t.at("type").as_str()?.to_string(), slots: named, salt })
        };
        let bytes = |v: &Py| v.as_str().and_then(|n| n.parse::<u64>().ok());
        let slots = entries("keyslots")?;
        let sizes: Vec<u64> = slots.iter().filter_map(|(_, slot)| bytes(slot.at("area").at("size"))).collect();
        let room = bytes(dump.at("config").at("keyslots_size"));
        // (a header can have other requirements, such as a disk that encrypts by itself)
        let required = dump.at("config").at("requirements").at("mandatory").as_list().unwrap_or(&[]).iter();
        let required = required.filter_map(Py::as_str).any(|r| r.contains("reencrypt"));
        Some(Header {
            unfinished: required || slots.iter().any(|(_, slot)| slot.at("type").as_str() == Some("reencrypt")),
            full: room.zip(sizes.iter().max()).is_some_and(|(room, key)| sizes.iter().sum::<u64>() + key > room)
                || bytes(dump.at("config").at("json_size")).is_some_and(|room| text + ENTRY > room),
            slots: slots.into_iter().map(|(number, slot)| (number, slot.at("kdf").at("salt").as_str().map(str::to_string))).collect(),
            tokens: entries("tokens")?.into_iter().map(token).collect::<Option<_>>()?,
        })
    }

    /// The first slot without a key; None when another key has no room.
    pub fn free(&self) -> Option<String> {
        (0..if self.full { 0 } else { SLOTS }).map(|n| n.to_string()).find(|n| !self.slots.iter().any(|(slot, _)| slot == n))
    }

    /// Whether the partition is being encrypted anew and that has not come to its end. Its slots are not to be touched then: some have the
    /// new key and some the old one, and both are needed.
    pub fn unfinished(&self) -> bool {
        self.unfinished
    }

    /// The salt of the key in `slot`.
    pub fn salt(&self, slot: &str) -> Option<&str> {
        self.slots.iter().find(|(n, _)| n == slot)?.1.as_deref()
    }

    /// The marks of earlier installs, `new` being the slot of this one's key file. A token that names several slots is not one that the
    /// installer wrote, a slot that another token names as well serves something else too, and one with another salt than the mark has
    /// has another key by now, maybe a person's: all are left alone.
    pub fn marked(&self, new: &str) -> Vec<Marked> {
        let others = |number: &str, slot: &String| self.tokens.iter().any(|t| t.number != number && t.slots.contains(slot));
        self.tokens
            .iter()
            .filter(|t| t.kind == MARK)
            .filter_map(|t| match &t.slots[..] {
                [] => Some(Marked { token: t.number.clone(), slot: None }),
                [slot] if slot != new && t.salt.is_some() && t.salt.as_deref() == self.salt(slot) && !others(&t.number, slot) => {
                    Some(Marked { token: t.number.clone(), slot: Some(slot.clone()) })
                }
                _ => None,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A header as cryptsetup prints it, shortened: slots, and tokens as (number, type, slots), each with its slot's salt.
    fn header(slots: &[&str], tokens: &[(&str, &str, &[&str])]) -> Header {
        let slots: Vec<String> = slots
            .iter()
            .map(|s| format!(r#""{s}":{{"type":"luks2","key_size":64,"kdf":{{"type":"pbkdf2","iterations":1000,"salt":"salt {s}"}}}}"#))
            .collect();
        let salt = |named: &[&str]| named.first().map(|s| format!(r#","salt":"salt {s}""#)).unwrap_or_default();
        let tokens: Vec<String> =
            tokens.iter().map(|(n, kind, named)| format!(r#""{n}":{{"type":"{kind}","keyslots":{named:?}{}}}"#, salt(named))).collect();
        let text = format!(
            r#"{{"keyslots":{{{}}},"tokens":{{{}}},"segments":{{}},"digests":{{}},"config":{{}}}}"#,
            slots.join(","),
            tokens.join(",")
        );
        Header::read(&text).expect(&text)
    }

    fn slots_to_go(h: &Header, new: &str) -> Vec<Option<String>> {
        h.marked(new).into_iter().map(|m| m.slot).collect()
    }

    /// Only the slot that an earlier install marked goes: not the password's, not a recovery key's (the same 1000 rounds), not the new one.
    #[test]
    fn only_a_marked_slot_of_an_earlier_install_goes() {
        let h = header(&["0", "1", "2", "3"], &[("0", MARK, &["0"]), ("1", "systemd-recovery", &["2"]), ("2", MARK, &["3"])]);
        assert_eq!(h.marked("3"), [Marked { token: "0".into(), slot: Some("0".into()) }]);
        assert_eq!(header(&["0", "1"], &[]).marked("1"), [], "no mark: nothing goes");
        assert_eq!(header(&["0", "1"], &[("0", "systemd-recovery", &["0"])]).marked("1"), []);
    }

    #[test]
    fn a_mark_that_is_not_certain_removes_nothing() {
        assert_eq!(slots_to_go(&header(&["0", "1", "2"], &[("0", MARK, &["0", "1"])]), "2"), [], "a token that names two slots");
        assert_eq!(slots_to_go(&header(&["0", "1"], &[("0", MARK, &["0"]), ("1", "clevis", &["0"])]), "1"), [], "another's slot too");
        assert_eq!(slots_to_go(&header(&["0", "1"], &[("0", MARK, &["0"]), ("1", MARK, &["0", "1"])]), "1"), []);
        assert_eq!(slots_to_go(&header(&["1"], &[("0", MARK, &["7"])]), "1"), [], "a slot that is not there");
        assert_eq!(slots_to_go(&header(&["1"], &[("0", MARK, &[])]), "1"), [None], "its slot is gone: the mark alone goes");
    }

    /// `cryptsetup luksChangeKey` gives a slot another key under its old number, and its token stays.
    #[test]
    fn a_slot_that_got_another_key_stays() {
        let of = |salt: &str| {
            let text = format!(
                r#"{{"keyslots":{{"0":{{"kdf":{{"salt":"now"}}}},"1":{{}}}},"tokens":{{"0":{{"type":"{MARK}","keyslots":["0"]{salt}}}}}}}"#
            );
            slots_to_go(&Header::read(&text).unwrap(), "1")
        };
        assert_eq!(of(r#","salt":"now""#), [Some("0".to_string())]);
        assert_eq!(of(r#","salt":"before""#), []);
        assert_eq!(of(""), [], "a mark without it says nothing of the key");
        let text = format!(r#"{{"keyslots":{{"0":{{}}}},"tokens":{{"0":{{"type":"{MARK}","keyslots":["0"]}}}}}}"#);
        assert_eq!(slots_to_go(&Header::read(&text).unwrap(), "1"), [], "neither has one");
    }

    /// As cryptsetup 2.8.9 leaves it after `reencrypt --init-only`: a slot for the new key and one that is no key, which takes all the room.
    #[test]
    fn an_encryption_that_is_being_made_anew_is_told_from_a_full_header() {
        let of = |last: &str, config: &str| {
            let text = format!(
                r#"{{"keyslots":{{"0":{{"type":"luks2","area":{{"size":"258048"}}}},"1":{{"type":"luks2","area":{{"size":"258048"}}}}{last}}},"tokens":{{}},"config":{{"keyslots_size":"16744448"{config}}}}}"#
            );
            let header = Header::read(&text).unwrap();
            (header.unfinished(), header.free())
        };
        let (slot, required) =
            (r#","3":{"type":"reencrypt","area":{"size":"15970304"}}"#, r#","requirements":{"mandatory":["online-reencrypt-v2"]}"#);
        assert_eq!(of(slot, required), (true, None));
        assert!(of(slot, "").0 && of("", required).0 && of("", r#","requirements":{"mandatory":["offline-reencrypt"]}"#).0);
        assert_eq!(of("", ""), (false, Some("2".into())));
        assert_eq!(of("", r#","requirements":{"mandatory":["opal"]}"#), (false, Some("2".into())), "another requirement");
    }

    #[test]
    fn the_new_key_gets_the_first_free_slot() {
        assert_eq!(header(&["0", "1", "3"], &[]).free().as_deref(), Some("2"));
        assert_eq!(header(&[], &[]).free().as_deref(), Some("0"));
        let all: Vec<String> = (0..SLOTS).map(|n| n.to_string()).collect();
        assert_eq!(header(&all.iter().map(String::as_str).collect::<Vec<_>>(), &[]).free(), None);
    }

    /// As cryptsetup 2.8.9 says it of a LUKS1 header with eight keys made into a LUKS2 one: `--new-key-slot 8` has no room there.
    #[test]
    fn a_header_without_room_has_no_free_slot() {
        let of = |keys: u32, room: &str| {
            let slots: Vec<String> = (0..keys).map(|n| format!(r#""{n}":{{"area":{{"type":"raw","size":"258048"}}}}"#)).collect();
            let text = format!(r#"{{"keyslots":{{{}}},"tokens":{{}},"config":{{"keyslots_size":"{room}"}}}}"#, slots.join(","));
            Header::read(&text).unwrap().free()
        };
        assert_eq!(of(8, "2064384"), None);
        assert_eq!(of(7, "2064384").as_deref(), Some("7"));
        assert_eq!(of(8, "16744448").as_deref(), Some("8"), "one that was made as LUKS2");
    }

    /// Large tokens of other programs fill the header's text long before the slots are used up.
    #[test]
    fn a_header_whose_text_is_full_has_no_free_slot() {
        let of = |less: usize| {
            let text = |token: usize| {
                let token = "x".repeat(token);
                format!(
                    r#"{{"keyslots":{{"0":{{}}}},"tokens":{{"0":{{"type":"a","keyslots":["0"],"its":"{token}"}}}},"config":{{"json_size":"12288"}}}}"#
                )
            };
            let text = text(12288 - ENTRY as usize - text(0).len() - less + 1);
            // (printed with blanks and lines, which do not count)
            Header::read(&text.replace(':', ": ").replace(',', ",\n    ")).unwrap().free()
        };
        assert_eq!((of(0), of(1).as_deref()), (None, Some("1")));
    }

    #[test]
    fn what_is_no_header_is_not_guessed_at() {
        for text in [
            "",
            "[]",
            "{}",
            r#"{"keyslots":{}}"#,
            r#"{"keyslots":{},"tokens":{"0":{"type":"x"}}}"#,
            r#"{"keyslots":{},"tokens":{"0":{"type":"x","keyslots":[0]}}}"#,
        ] {
            assert!(Header::read(text).is_none(), "{text}");
        }
        assert_eq!(mark("4", "c2FsdA=="), r#"{"type":"yggdrasil-keyfile","keyslots":["4"],"salt":"c2FsdA=="}"#);
    }
}
