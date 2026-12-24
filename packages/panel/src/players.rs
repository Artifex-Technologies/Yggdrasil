//! Music players on the session bus (MPRIS), for the panel and for yggdrasil-mediakey, which takes this file in as well: what a
//! player says of itself, and the one rule for which of several counts. So the notch, quick settings and the media keys mean the
//! same one.

use std::collections::HashMap;
use std::fmt;

use serde::de::{Deserialize, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use zbus::message::{Flags, Message};
use zbus::zvariant::{DynamicDeserialize, Signature, Type, Value};

pub const OBJECT: &str = "/org/mpris/MediaPlayer2";
pub const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
/// Only so many are looked at: a program may take names without end.
pub const CROWD: usize = 64;
/// A title or an artist is cut after so many characters.
const LONG: usize = 300;
/// The address of a cover with more bytes than this is none.
const ADDRESS: usize = 8192;
/// A message larger than this is not read. (Some players put a whole picture into an answer.)
const LARGE: usize = 8 << 20;

/// Whether this bus name is a player's. A stand-in for all players (playerctld) repeats another one and does not count.
pub fn is_player(name: &str) -> bool {
    name.strip_prefix("org.mpris.MediaPlayer2.").is_some_and(|n| n.split('.').next() != Some("playerctld"))
}

/// How a player stands among the others: the greatest counts, and what is named first here decides first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Standing {
    pub playing: bool,
    /// there is something to show: it plays, or names a song
    pub shown: bool,
    /// when it last began or stopped playing, in the order in which that was heard (0: nobody was listening yet)
    turn: u64,
    /// when it came to the bus, which numbers its connections
    came: u64,
}

impl Standing {
    pub fn new(playing: bool, title: &str, turn: u64, connection: &str) -> Standing {
        let came = connection.rsplit('.').next().and_then(|n| n.parse().ok()).unwrap_or(0);
        Standing { playing, shown: playing || !title.is_empty(), turn, came }
    }
}

/// The player that counts: one that plays before one that does not; of several that play the one that began last; when none
/// plays the one that played last. Where nobody knows that, the one that came to the bus last.
pub fn counts<T>(all: impl IntoIterator<Item = (Standing, T)>) -> Option<T> {
    all.into_iter().max_by_key(|(standing, _)| *standing).map(|(_, player)| player)
}

/// What a player says of itself, as far as it is of use here (None: not said, or of another type than it should be). The rest is
/// read past and not kept, however much it is: in zbus's own types each byte of a list takes 64.
#[derive(Default)]
pub struct Said {
    pub track: Option<Track>,
    pub status: Option<Status>,
    pub rate: Option<f64>,
    /// in microseconds
    pub position: Option<u64>,
}

/// The song it is at.
#[derive(Default)]
pub struct Track {
    pub id: String,
    pub title: String,
    pub artist: String,
    /// where its cover is
    pub art: Option<String>,
    /// in microseconds (0: not said)
    pub length: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Status {
    Playing,
    Paused,
    Stopped,
}

/// The question for everything it says. (A player that is gone is not started for it.)
pub fn question(player: &str) -> zbus::Result<Message> {
    Message::method_call(OBJECT, "GetAll")?
        .destination(player)?
        .interface("org.freedesktop.DBus.Properties")?
        .with_flags(Flags::NoAutoStart)?
        .build(&PLAYER)
}

/// What a message holds, when it is of this type and not too large.
pub fn read<T: for<'d> DynamicDeserialize<'d>>(m: &Message) -> Option<T> {
    if m.data().len() > LARGE {
        return None;
    }
    m.body().deserialize().ok()
}

/// A text of a player's on one line: no line breaks or other control characters, and not without end. (A name in Hebrew or
/// Arabic keeps the marks for its direction.)
pub fn clean(text: &str) -> String {
    let mut line = String::new();
    let breaks = |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}');
    for part in text.split(breaks).map(str::trim).filter(|p| !p.is_empty()) {
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(part);
        if line.len() > 4 * LONG {
            break;
        }
    }
    match line.char_indices().nth(LONG) {
        Some((at, _)) => format!("{}…", line[..at].trim_end()),
        None => line,
    }
}

/// What is said under one name.
enum Thing<'d> {
    Text(&'d str),
    Texts(Vec<&'d str>),
    Whole(u64),
    Real(f64),
    Track(Track),
    Other,
}

/// Something that is said as names, each with its value.
trait Names: Default {
    fn takes(&mut self, name: &str, says: Thing);
}

impl Names for Said {
    fn takes(&mut self, name: &str, says: Thing) {
        match (name, says) {
            ("Metadata", Thing::Track(track)) => self.track = Some(track),
            ("PlaybackStatus", Thing::Text("Playing")) => self.status = Some(Status::Playing),
            ("PlaybackStatus", Thing::Text("Paused")) => self.status = Some(Status::Paused),
            ("PlaybackStatus", Thing::Text(_)) => self.status = Some(Status::Stopped),
            ("Rate", Thing::Real(rate)) => self.rate = Some(rate),
            ("Position", Thing::Whole(us)) => self.position = Some(us),
            _ => {}
        }
    }
}

impl Names for Track {
    fn takes(&mut self, name: &str, says: Thing) {
        match (name, says) {
            ("mpris:trackid", Thing::Text(id)) => self.id = clean(id),
            ("xesam:title", Thing::Text(title)) => self.title = clean(title),
            ("xesam:artist", Thing::Text(artist)) => self.artist = clean(artist),
            ("xesam:artist", Thing::Texts(all)) => self.artist = clean(&all.join(", ")),
            ("mpris:artUrl", Thing::Text(art)) if (1..=ADDRESS).contains(&art.len()) => self.art = Some(art.to_string()),
            ("mpris:length", Thing::Whole(us)) => self.length = us,
            _ => {}
        }
    }
}

fn names<'d, T: Names, D: Deserializer<'d>>(d: D) -> Result<T, D::Error> {
    struct Reads<T>(T);
    impl<'d, T: Names> Visitor<'d> for Reads<T> {
        type Value = T;

        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("names and values")
        }

        fn visit_map<A: MapAccess<'d>>(mut self, mut all: A) -> Result<T, A::Error> {
            while let Some((name, says)) = all.next_entry()? {
                self.0.takes(name, says);
            }
            Ok(self.0)
        }
    }
    d.deserialize_map(Reads(T::default()))
}

impl Type for Said {
    const SIGNATURE: &'static Signature = <HashMap<&str, Value>>::SIGNATURE;
}

impl<'d> Deserialize<'d> for Said {
    fn deserialize<D: Deserializer<'d>>(d: D) -> Result<Said, D::Error> {
        names(d)
    }
}

impl<'d> Deserialize<'d> for Track {
    fn deserialize<D: Deserializer<'d>>(d: D) -> Result<Track, D::Error> {
        names(d)
    }
}

impl<'d> Deserialize<'d> for Thing<'d> {
    fn deserialize<D: Deserializer<'d>>(d: D) -> Result<Thing<'d>, D::Error> {
        struct Reads;
        impl<'d> Visitor<'d> for Reads {
            type Value = Thing<'d>;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a type and a value of it")
            }

            fn visit_seq<A: SeqAccess<'d>>(self, mut both: A) -> Result<Thing<'d>, A::Error> {
                // (no number of a player's is below zero)
                let says = match both.next_element::<&str>()?.unwrap_or_default() {
                    "s" | "o" => both.next_element()?.map(Thing::Text),
                    "as" => both.next_element()?.map(Thing::Texts),
                    "x" => both.next_element::<i64>()?.map(|n| Thing::Whole(n.max(0) as u64)),
                    "i" => both.next_element::<i32>()?.map(|n| Thing::Whole(n.max(0) as u64)),
                    "t" => both.next_element()?.map(Thing::Whole),
                    "u" => both.next_element::<u32>()?.map(|n| Thing::Whole(n.into())),
                    "d" => both.next_element()?.map(Thing::Real),
                    "a{sv}" => both.next_element()?.map(Thing::Track),
                    _ => both.next_element::<IgnoredAny>()?.map(|_| Thing::Other),
                };
                Ok(says.unwrap_or(Thing::Other))
            }
        }
        d.deserialize_any(Reads)
    }
}
