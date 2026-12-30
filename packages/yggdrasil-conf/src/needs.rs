//! What an optional part of the operating system needs of the system it goes into, before it is of any use there: the `needs` of an entry
//! in the OS's list (docs/CONTRACTS.md). The installer, its install program and the offers on the installed system read it here,
//! so that none of them offers what another one leaves out.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Need {
    /// The system starts with Secure Boot on, no matter whose keys the firmware holds, or it can: its install signed the boot files and
    /// the firmware holds that key, or gets it at a new system's first start.
    SecureBoot,
    /// The system disk is encrypted.
    Encryption,
}

/// The needs that these words name (None: something in the list that is no word). None when one of them is not known here: a newer list
/// may ask for something that this program cannot tell, and then the part is not offered.
pub fn read<'a>(words: impl IntoIterator<Item = Option<&'a str>>) -> Option<Vec<Need>> {
    let need = |word: Option<&str>| match word? {
        "secure-boot" => Some(Need::SecureBoot),
        "encryption" => Some(Need::Encryption),
        _ => None,
    };
    words.into_iter().map(need).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_word_that_is_not_known_is_enough_to_say_no() {
        assert_eq!(read([Some("secure-boot"), Some("encryption")]), Some(vec![Need::SecureBoot, Need::Encryption]));
        assert_eq!(read([]), Some(vec![]));
        for odd in [Some("Secure-Boot"), Some("tpm"), Some(""), None] {
            assert_eq!(read([Some("encryption"), odd]), None, "{odd:?}");
        }
    }
}
