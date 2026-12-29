//! What plays, for Fylgja, quick settings and the media keys. One thread hears the session bus and follows the music players
//! (MPRIS) by what they tell by themselves: names that come and go, PropertiesChanged, Seeked. The panel hears of it only when
//! something changed. Nothing is asked again and again: the place in a song is counted on from the last known one, and asked for
//! anew when the notch or quick settings opens.
//!
//! The thread waits for no answer: a question goes out, and what comes back is one more message among the others. So a player that
//! is stuck, that floods the bus or talks nonsense costs nothing but itself. (A call that waits would hang for good in a flood:
//! zbus hands over no message while an earlier one was not taken.)

use std::collections::HashMap;
use std::io;
use std::num::NonZeroU32;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_channel::{Receiver, Sender};
use async_io::{Async, Timer};
use futures_lite::{future, StreamExt};
use zbus::connection::socket::{ReadHalf, Socket, Split, WriteHalf};
use zbus::connection::Builder;
use zbus::export::async_trait::async_trait;
use zbus::message::{Flags, Message, Type};
use zbus::{Connection, MessageStream};

use crate::players::{self, Said, Standing, Status, Track, CROWD, OBJECT, PLAYER};

const BUS: &str = "org.freedesktop.DBus";
/// The bus tells when a player's name comes or goes.
const NAMES: &str = "type='signal',sender='org.freedesktop.DBus',interface='org.freedesktop.DBus',member='NameOwnerChanged',\
                     arg0namespace='org.mpris.MediaPlayer2'";
/// How long the last song stays when its player stops or names none: many do for a moment between two songs.
const GAP: Duration = Duration::from_secs(if cfg!(test) { 5 } else { 1 });
/// A place in the song that is off by less is not told, in microseconds.
const NEAR: u64 = 500_000;
/// How long the bus is left alone after the connection to it broke.
const AGAIN: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 10 });

/// What Fylgja and quick settings show of a song.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Media {
    /// The player's D-Bus name (org.mpris.MediaPlayer2.…).
    pub bus: String,
    pub title: String,
    pub artist: String,
    pub playing: bool,
    /// Where the cover is, as the player says it: the address of a file or on the web (covers.rs).
    pub art: Option<String>,
    /// How far into the song, and how long it is, in microseconds (0 when the player does not say).
    pub pos_us: u64,
    pub len_us: u64,
}

/// A place in a song: where it was at that moment, and how fast it goes on from there (0: not at all).
#[derive(Clone, Copy, Debug)]
struct Place {
    us: u64,
    at: Instant,
    speed: f64,
}

impl Place {
    fn now(&self, now: Instant) -> u64 {
        // (a number below zero, or too large, becomes the least or the largest there is)
        (self.us as f64 + now.saturating_duration_since(self.at).as_micros() as f64 * self.speed) as u64
    }
}

/// What plays, as it was told: the place in it goes on by the clock.
#[derive(Clone, Debug)]
pub struct Song {
    media: Media,
    place: Place,
}

impl Song {
    /// One that stands still, for the documentation's pictures.
    pub fn still(media: Media) -> Song {
        Song { place: Place { us: media.pos_us, at: Instant::now(), speed: 0.0 }, media }
    }

    pub fn now(&self, now: Instant) -> Media {
        let mut m = self.media.clone();
        m.pos_us = self.place.now(now);
        if m.len_us > 0 {
            m.pos_us = m.pos_us.min(m.len_us.max(self.place.us));
        }
        m
    }
}

enum Ask {
    Look,
    Press(String, &'static str),
}

/// What the panel has of the thread.
#[derive(Clone)]
pub struct Players {
    asks: Sender<Ask>,
    counts: Arc<Mutex<String>>,
}

/// No thread: nothing plays, and nobody hears what is asked.
impl Default for Players {
    fn default() -> Players {
        Players { asks: async_channel::unbounded().0, counts: Default::default() }
    }
}

impl Players {
    /// Somebody looks from now on: every player is asked where it is.
    pub fn look(&self) {
        let _ = self.asks.try_send(Ask::Look);
    }

    /// The player with this name is told to do this (PlayPause, Next, Previous).
    pub fn press(&self, bus: &str, what: &'static str) {
        let _ = self.asks.try_send(Ask::Press(bus.to_string(), what));
    }

    /// The name of the player that counts, for the media keys (empty: there is none).
    pub fn counts(&self) -> String {
        self.counts.lock().unwrap().clone()
    }
}

/// A connection to the bus over this socket that no message ends which another program sends. zbus reads a flag or a field of the
/// header that it does not know since 5.19.1 by itself; what is left for this one is a file that comes while the connection is still
/// being made (zbus keeps it, and the next message without one is the end), and a header it cannot read at all.
pub fn over(socket: UnixStream) -> zbus::Result<Builder<'static>> {
    let (from, writes) = Async::new(socket)?.split().take();
    let reads: Box<dyn ReadHalf> = Box::new(PassesOver { from, part: vec![0; 1 << 16] });
    let writes: Box<dyn WriteHalf> = Box::new(writes);
    Ok(Builder::socket(Split::new(reads, writes)))
}

#[derive(Debug)]
struct PassesOver {
    from: Arc<Async<UnixStream>>,
    /// what came last
    part: Vec<u8>,
}

impl PassesOver {
    /// Until there are so many bytes.
    async fn fills(&mut self, bytes: &mut Vec<u8>, long: usize) -> io::Result<()> {
        while bytes.len() < long {
            let most = self.part.len().min(long - bytes.len());
            match self.from.recvmsg(&mut self.part[..most]).await?.0 {
                0 => return Err(io::ErrorKind::UnexpectedEof.into()),
                read => bytes.extend_from_slice(&self.part[..read]),
            }
        }
        Ok(())
    }
}

#[async_trait]
impl ReadHalf for PassesOver {
    /// Files that come with a message are taken, and closed at once: dbus-broker hangs up on somebody who takes none.
    fn can_pass_unix_fd(&self) -> bool {
        true
    }

    async fn recvmsg(&mut self, bytes: &mut [u8]) -> io::Result<(usize, Vec<OwnedFd>)> {
        self.from.recvmsg(bytes).await
    }

    async fn receive_message(&mut self, number: u64, had: &mut Vec<u8>, files: &mut Vec<OwnedFd>) -> zbus::Result<Message> {
        /// A message that is there as a whole, for zbus's own reading.
        #[derive(Debug)]
        struct Whole(io::Cursor<Vec<u8>>);
        #[async_trait]
        impl ReadHalf for Whole {
            async fn recvmsg(&mut self, bytes: &mut [u8]) -> io::Result<(usize, Vec<OwnedFd>)> {
                Ok((io::Read::read(&mut self.0, bytes)?, vec![]))
            }
        }
        // (what came with the beginning: zbus would keep it for a later message, and read none without files until then)
        files.clear();
        loop {
            // its first bytes say how long it is
            self.fills(had, 16).await?;
            let reads = match had[0] {
                b'l' => u32::from_le_bytes,
                b'B' => u32::from_be_bytes,
                // nobody knows then where the next one begins
                _ => return Err(zbus::Error::IncorrectEndian),
            };
            let long = |at: usize| reads([had[at], had[at + 1], had[at + 2], had[at + 3]]) as usize;
            let long = (16 + long(12)).next_multiple_of(8) + long(4);
            if long > 128 << 20 {
                return Err(zbus::Error::ExcessData);
            }
            self.fills(had, long).await?;
            let rest = had.split_off(long);
            let one = std::mem::replace(had, rest);
            if let Ok(m) = Whole(io::Cursor::new(one)).receive_message(number, &mut vec![], files).await {
                return Ok(m);
            }
        }
    }
}

/// Follows the players on the bus that `connect` reaches, until the last `Players` is gone. `tell` hears what plays each time that
/// is something else.
pub fn follow(
    connect: impl Fn() -> zbus::Result<Builder<'static>> + Send + 'static,
    tell: impl Fn(Option<Song>) + Send + 'static,
) -> Players {
    let (asks, asked) = async_channel::unbounded();
    let players = Players { asks, counts: Default::default() };
    let counts = players.counts.clone();
    std::thread::spawn(move || {
        let mut was_there = false;
        loop {
            // (no thread of zbus's own for this connection, and few messages in store: each can be as large as its sender likes)
            match connect().and_then(|b| zbus::block_on(b.internal_executor(false).max_queued(1).build())) {
                Ok(conn) => {
                    was_there = true;
                    let reads = async {
                        loop {
                            conn.executor().tick().await
                        }
                    };
                    let Err(e) = zbus::block_on(future::or(hear(&conn, &asked, &counts, &tell), reads)) else { return };
                    eprintln!("yggdrasil-panel: no music players for now, the session bus is gone: {e}");
                    counts.lock().unwrap().clear();
                    tell(None);
                }
                Err(e) if !was_there => return eprintln!("yggdrasil-panel: no session bus, so no music players: {e}"),
                Err(_) => {}
            }
            std::thread::sleep(AGAIN);
            // (a button pressed meanwhile is not for the players that are there then)
            while asked.try_recv().is_ok() {}
        }
    });
    players
}

enum Event {
    Asked(Ask),
    Heard(Option<zbus::Result<Message>>),
    Due,
    End,
}

async fn hear(conn: &Connection, asked: &Receiver<Ask>, counts: &Mutex<String>, tell: &impl Fn(Option<Song>)) -> zbus::Result<()> {
    let mut heard = MessageStream::from(conn);
    let mut room = Room::new();
    loop {
        for m in std::mem::take(&mut room.out.0) {
            conn.send(&m).await?;
        }
        let due = room.due().map_or_else(Timer::never, Timer::at);
        // the panel's own questions come first, so that a flood does not hold them up
        let ask = async { asked.recv().await.map_or(Event::End, Event::Asked) };
        let time = async {
            due.await;
            Event::Due
        };
        let event = future::or(ask, future::or(async { Event::Heard(heard.next().await) }, time)).await;
        let now = Instant::now();
        match event {
            Event::Asked(Ask::Look) => room.looks(),
            Event::Asked(Ask::Press(bus, what)) => room.presses(&bus, what),
            Event::Heard(Some(m)) => room.hears(&m?, now),
            Event::Heard(None) => return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof).into()),
            Event::Due => {}
            Event::End => return Ok(()),
        }
        room.goes_on(now);
        let news = room.news(now);
        *counts.lock().unwrap() = room.counts();
        if let Some(song) = news {
            tell(song);
        }
    }
}

/// What is still to be sent.
#[derive(Default)]
struct Out(Vec<Message>);

impl Out {
    /// Its number, by which the answer is known.
    fn send(&mut self, m: zbus::Result<Message>) -> Option<NonZeroU32> {
        let m = m.ok()?;
        let number = m.primary_header().serial_num();
        self.0.push(m);
        Some(number)
    }

    /// A question to the bus itself, about this.
    fn ask_bus(&mut self, what: &'static str, of: Option<&str>) -> Option<NonZeroU32> {
        let call = || {
            let m = Message::method_call("/org/freedesktop/DBus", what)?.destination(BUS)?.interface(BUS)?;
            match of {
                Some(of) => m.build(&of),
                None => m.build(&()),
            }
        };
        self.send(call())
    }
}

/// How much one of them may say: a few hundred messages at once, and some every second for ever. One that says more is not listened
/// to for a moment, and then asked how it stands. Only for a moment: a browser says twenty things of each video, so somebody who
/// looks through short ones is past this after a minute.
struct Patience {
    left: f64,
    at: Instant,
    until: Option<Instant>,
}

impl Patience {
    const FULL: f64 = 240.0;
    const EACH_SECOND: f64 = 4.0;
    const PAUSE: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 2 });

    fn new() -> Patience {
        Patience { left: Patience::FULL, at: Instant::now(), until: None }
    }

    /// Whether this message is still listened to. With the one that is too much `stop` is called, once.
    fn bears<T>(&mut self, m: &Message, now: Instant, stop: impl FnOnce() -> T) -> bool {
        if self.until.is_some() {
            return false; // it was on its way
        }
        self.left = (self.left + now.saturating_duration_since(self.at).as_secs_f64() * Patience::EACH_SECOND).min(Patience::FULL);
        self.at = now;
        self.left -= 1.0 + m.data().len() as f64 / 65536.0;
        if self.left > 0.0 {
            return true;
        }
        self.until = Some(now + Patience::PAUSE);
        stop();
        false
    }

    /// Whether the pause is over with this.
    fn is_back(&mut self, now: Instant) -> bool {
        if self.until.is_none_or(|u| u > now) {
            return false;
        }
        (self.until, self.at, self.left) = (None, now, Patience::FULL / 6.0);
        true
    }
}

/// A program with a player's name, or with several: that is one player all the same.
struct Player {
    names: Vec<String>,
    /// its song (where in it: `place`)
    song: Media,
    track: String,
    paused: bool,
    rate: f64,
    place: Place,
    turn: u64,
    /// it was there before anybody listened, and nothing is known of it yet
    old: bool,
    /// the question it has not answered yet, and whether another one is due after that
    asked: Option<NonZeroU32>,
    again: bool,
    patience: Patience,
}

impl Player {
    fn new(name: &str, old: bool) -> Player {
        Player {
            names: vec![name.to_string()],
            song: Media { bus: name.to_string(), ..Media::default() },
            track: String::new(),
            paused: false,
            rate: 1.0,
            place: Place { us: 0, at: Instant::now(), speed: 0.0 },
            turn: 0,
            old,
            asked: None,
            again: false,
            patience: Patience::new(),
        }
    }

    /// Asks it for everything, one question at a time.
    fn ask(&mut self, connection: &str, out: &mut Out) {
        match self.asked {
            None => self.asked = out.send(players::question(connection)),
            Some(_) => self.again = true,
        }
    }

    /// Takes in what it says of itself: `all` there is, or what changed. Whether it is at another song now, or goes on otherwise.
    fn takes(&mut self, said: Said, all: bool, turn: &mut u64, now: Instant) -> bool {
        let (mut news, mut us) = (false, self.place.now(now));
        if let Some(Track { id, title, artist, art, length }) = said.track.or(all.then(Track::default)) {
            if (&title, &artist, &id) != (&self.song.title, &self.song.artist, &self.track) {
                (news, us) = (true, 0);
            }
            (self.song.title, self.song.artist, self.track) = (title, artist, id);
            (self.song.art, self.song.len_us) = (art, length);
        }
        if let Some(status) = said.status.or(all.then_some(Status::Stopped)) {
            let playing = status == Status::Playing;
            if playing != self.song.playing {
                news = true;
                // (nobody knows since when one plays that did when the panel came)
                if !(all && self.old) {
                    *turn += 1;
                    self.turn = *turn;
                }
            }
            self.song.playing = playing;
            self.paused = status == Status::Paused;
        }
        if let Some(rate) = said.rate.or(all.then_some(1.0)) {
            // (0 is how a browser says that a video which plays waits for the net)
            let rate = if rate.is_finite() { rate.clamp(-100.0, 100.0) } else { 1.0 };
            news |= rate != self.rate;
            self.rate = rate;
        }
        us = said.position.unwrap_or(us);
        self.old &= !all;
        self.place = Place { us, at: now, speed: if self.song.playing { self.rate } else { 0.0 } };
        news
    }
}

/// The signals of one player.
fn rule(connection: &str) -> String {
    format!("type='signal',sender='{connection}',path='{OBJECT}'")
}

/// The players, each under its connection to the bus.
struct Room {
    all: HashMap<String, Player>,
    out: Out,
    /// the questions to the bus that wait for an answer: which names there are, and who has this one
    list: Option<NonZeroU32>,
    owners: HashMap<NonZeroU32, String>,
    names: Patience,
    /// so often did one of them begin or stop playing
    turn: u64,
    told: Option<Song>,
    gap: Option<Instant>,
}

impl Room {
    fn new() -> Room {
        let (all, owners) = (HashMap::new(), HashMap::new());
        let mut room = Room { all, out: Out::default(), list: None, owners, names: Patience::new(), turn: 0, told: None, gap: None };
        room.listens();
        room
    }

    /// Names that come and go are heard from here on, and those there are now are asked for.
    fn listens(&mut self) {
        self.out.ask_bus("AddMatch", Some(NAMES));
        self.owners.clear();
        self.list = self.out.ask_bus("ListNames", None);
    }

    fn looks(&mut self) {
        for (connection, p) in &mut self.all {
            // (also one that still owes an answer: it may be back)
            (p.asked, p.again) = (None, false);
            p.ask(connection, &mut self.out);
        }
    }

    fn presses(&mut self, bus: &str, what: &'static str) {
        let call = || {
            let m = Message::method_call(OBJECT, what)?.destination(bus)?.interface(PLAYER)?;
            m.with_flags(Flags::NoReplyExpected)?.with_flags(Flags::NoAutoStart)?.build(&())
        };
        self.out.send(call());
    }

    /// When something is to be done although nobody says anything.
    fn due(&self) -> Option<Instant> {
        self.all.values().map(|p| &p.patience).chain([&self.names]).filter_map(|p| p.until).chain(self.gap).min()
    }

    fn goes_on(&mut self, now: Instant) {
        if self.names.is_back(now) {
            self.listens();
        }
        for (connection, p) in &mut self.all {
            if p.patience.is_back(now) {
                self.out.ask_bus("AddMatch", Some(&rule(connection)));
                p.ask(connection, &mut self.out);
            }
        }
    }

    /// A message from the bus. (Who sent it is what the bus says, so nobody speaks for another.)
    fn hears(&mut self, m: &Message, now: Instant) {
        let head = m.header();
        let from = head.sender().map_or("", |s| s.as_str());
        let name = head.member().map_or("", |s| s.as_str());
        match m.message_type() {
            Type::Signal if from == BUS && name == "NameOwnerChanged" => {
                if self.names.bears(m, now, || self.out.ask_bus("RemoveMatch", Some(NAMES))) {
                    if let Some((name, _, owner)) = players::read::<(String, String, String)>(m) {
                        self.belongs(&name, &owner, false);
                    }
                }
            }
            Type::Signal => {
                let Some(p) = self.all.get_mut(from) else { return };
                if !p.patience.bears(m, now, || self.out.ask_bus("RemoveMatch", Some(&rule(from)))) {
                    return;
                }
                match (head.interface().map_or("", |i| i.as_str()), name) {
                    ("org.freedesktop.DBus.Properties", "PropertiesChanged") => {
                        let Some((of, said, gone)) = players::read::<(String, Said, Vec<String>)>(m) else { return };
                        // (what is only named without its value is asked for, and where the next song is at)
                        let asks = |g: &String| ["Metadata", "PlaybackStatus", "Rate"].contains(&g.as_str());
                        if of == PLAYER && (p.takes(said, false, &mut self.turn, now) || gone.iter().any(asks)) {
                            p.ask(from, &mut self.out);
                        }
                    }
                    (PLAYER, "Seeked") => {
                        if let Some(us) = players::read::<i64>(m) {
                            p.place = Place { us: us.max(0) as u64, at: now, ..p.place };
                        }
                    }
                    _ => {}
                }
            }
            Type::MethodReturn | Type::Error => {
                let (answers, fine) = (head.reply_serial(), m.message_type() == Type::MethodReturn);
                if from == BUS {
                    if self.list.is_some() && answers == self.list {
                        self.list = None;
                        self.lists(players::read(m).unwrap_or_default());
                    } else if let Some(name) = answers.and_then(|a| self.owners.remove(&a)) {
                        if let Some(owner) = players::read::<String>(m).filter(|_| fine) {
                            self.belongs(&name, &owner, true);
                        }
                    }
                    return;
                }
                let Some(p) = self.all.get_mut(from).filter(|p| p.asked.is_some() && p.asked == answers) else { return };
                p.asked = None;
                if let Some(said) = players::read(m).filter(|_| fine) {
                    p.takes(said, true, &mut self.turn, now);
                }
                if std::mem::take(&mut p.again) {
                    p.ask(from, &mut self.out);
                }
            }
            Type::MethodCall => {}
        }
    }

    /// The names there are now.
    fn lists(&mut self, mut names: Vec<String>) {
        names.retain(|n| players::is_player(n));
        // (some may have gone while the bus was not listened to)
        let gone: Vec<String> = self.all.values().flat_map(|p| &p.names).filter(|n| !names.contains(n)).cloned().collect();
        for name in gone {
            self.belongs(&name, "", true);
        }
        for name in names.into_iter().take(CROWD) {
            if let Some(number) = self.out.ask_bus("GetNameOwner", Some(&name)) {
                self.owners.insert(number, name);
            }
        }
    }

    /// This name is this connection's now, or nobody's.
    fn belongs(&mut self, name: &str, owner: &str, old: bool) {
        if !players::is_player(name) {
            return;
        }
        self.all.retain(|connection, p| {
            p.names.retain(|n| n != name || connection == owner);
            let Some(first) = p.names.first() else {
                self.out.ask_bus("RemoveMatch", Some(&rule(connection)));
                return false;
            };
            p.song.bus.clone_from(first);
            true
        });
        let room = !owner.is_empty() && self.all.len() < CROWD;
        match self.all.get_mut(owner) {
            Some(p) if p.names.iter().any(|n| n == name) => {}
            Some(p) => p.names.push(name.to_string()),
            None if !room => {}
            None => {
                let mut p = Player::new(name, old);
                self.out.ask_bus("AddMatch", Some(&rule(owner)));
                p.ask(owner, &mut self.out);
                self.all.insert(owner.to_string(), p);
            }
        }
    }

    /// The player that counts, and how it stands.
    fn best(&self) -> Option<(Standing, &Player)> {
        let all = self.all.iter().map(|(connection, p)| (Standing::new(p.song.playing, &p.song.title, p.turn, connection), p));
        players::counts(all.map(|(s, p)| (s, (s, p))))
    }

    /// The name of the player that counts: the one that is shown, if there is one.
    fn counts(&self) -> String {
        let shown = self.told.as_ref().map(|t| &t.media.bus);
        shown.or(self.best().map(|(_, p)| &p.song.bus)).cloned().unwrap_or_default()
    }

    /// What there is to tell: what plays, when that is another song than was told last or goes on otherwise.
    fn news(&mut self, now: Instant) -> Option<Option<Song>> {
        let best = self.best().filter(|(standing, _)| standing.shown);
        let next = best.map(|(_, p)| Song { media: p.song.clone(), place: p.place });
        // the player that was told of last, if it is between two songs now
        let between = self.told.as_ref().filter(|t| t.media.playing).is_some_and(|t| {
            let p = self.all.values().find(|p| p.song.bus == t.media.bus);
            p.is_some_and(|p| !(p.song.playing || p.paused) || p.song.title.is_empty() && !t.media.title.is_empty())
                && !next.as_ref().is_some_and(|n| n.media.playing && n.media.bus != t.media.bus)
        });
        if between && *self.gap.get_or_insert(now + GAP) > now {
            return None;
        }
        self.gap = None;
        let same = match (&next, &self.told) {
            (None, None) => true,
            (Some(a), Some(b)) => {
                a.media == b.media && a.place.speed == b.place.speed && a.place.now(now).abs_diff(b.place.now(now)) < NEAR
            }
            _ => false,
        };
        (!same).then(|| {
            self.told = next.clone();
            next
        })
    }
}
