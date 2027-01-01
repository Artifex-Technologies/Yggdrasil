//! Why a download of step 8 failed (YGG-507), from what pacman and flatpak said about it: one sentence for the person that is
//! true (what the program did not say is not guessed), and the program's own last lines for the log.
//!
//! The words are those pacman 7.1.0 and flatpak 1.18.6 print into a pipe, in English (sys.rs, `stream`), each failure made on
//! throwaway roots with made-up repositories; the tests hold them (some paths and numbers shortened). pacman ends with
//! `error: failed to ... (REASON)`, but its reason for a download says little: `download library error` is a server that
//! refuses as well as a disk that takes no more, `invalid url for server` a name that cannot be looked up, so the lines about
//! each file decide there. A package whose key is missing ends with `unexpected error` or `could not find or read file`.

use crate::py::tail_chars;
use crate::sys::Output;

/// At most this many of the program's lines go into the log, each of at most this many characters.
const LINES: usize = 8;
const CHARS: usize = 400;

/// At most this many of the servers that were not reached are named to the person.
const SERVERS: usize = 3;

/// What is known about a failure.
#[derive(Debug, PartialEq)]
pub enum Why {
    DiskFull,
    /// The disk took no more, and the program does not say why (pacman's downloads: its file lists, or all without CheckSpace).
    NotWritten,
    Signature,
    Conflict,
    FileConflict,
    /// These servers could not be looked up or connected to, and nothing else is known to have failed. Another one may have
    /// answered (pacman says nothing about that on standard error), so this does not say that there is no internet. After a
    /// redirect flatpak, and pacman when the second server never answers, name the first server, which did answer.
    NotReached(Vec<String>),
    /// A server was reached, or may have been: an answer like 404, a download cut off, one too slow, one silent once connected.
    Download,
    Unknown,
}

impl Why {
    /// The rest of "could not install X: ".
    pub fn sentence(self, program: &str) -> String {
        match self {
            Why::DiskFull => "there isn't enough free space on the disk".into(),
            Why::NotWritten => "it couldn't be written to the disk".into(),
            Why::Signature => "the signature check failed".into(),
            Why::Conflict => "some packages conflict with each other".into(),
            Why::FileConflict => "a package's files conflict with existing files or another package's files".into(),
            Why::NotReached(mut servers) => {
                let more = servers.len().saturating_sub(SERVERS);
                if more > 0 {
                    servers.truncate(SERVERS);
                    servers.push(format!("{more} more"));
                }
                match servers.split_last() {
                    Some((last, others)) if !others.is_empty() => {
                        let comma = if others.len() > 1 { "," } else { "" };
                        format!("couldn't reach the download servers {}{comma} and {last}", others.join(", "))
                    }
                    _ => format!("couldn't reach the download server {}", servers.concat()),
                }
            }
            Why::Download => "the download failed".into(),
            Why::Unknown => format!("{program} stopped with an error (see the installer's log)"),
        }
    }
}

/// Why a `pacman -S...` failed, from its standard error.
pub fn pacman(stderr: &str) -> Why {
    let errors: Vec<&str> = stderr.lines().filter_map(|l| l.trim_end().strip_prefix("error: ")).collect();
    let said = |text: &str| errors.iter().any(|l| l.contains(text));
    // the last word is pacman's own reason; an error before it may be one it got over (a mirror that did not answer)
    let last = errors.iter().rfind(|l| l.starts_with("failed to ") || l.starts_with("database '")).copied().unwrap_or("");
    let reason = |text: &str| last.ends_with(&format!("({text})"));
    if reason("not enough free disk space") {
        return Why::DiskFull;
    }
    if reason("conflicting dependencies") {
        return Why::Conflict;
    }
    if reason("conflicting files") {
        return Why::FileConflict;
    }
    if last.ends_with("(PGP signature))") || said("required key missing from keyring") {
        return Why::Signature;
    }
    if reason("transaction aborted") && errors.iter().any(|l| l.starts_with("could not extract ") && l.ends_with("(Write failed)")) {
        return Why::NotWritten;
    }
    if !["download library error", "failed to retrieve some files", "invalid url for server"].iter().any(|r| reason(r)) {
        return Why::Unknown;
    }
    // "failed retrieving file 'FILE' from SERVER : CURL'S WORDS"
    let files: Vec<(&str, &str)> = errors
        .iter()
        .filter(|l| l.starts_with("failed retrieving file "))
        .filter_map(|l| l.split_once(" : "))
        .filter_map(|(file, words)| Some((file.rsplit_once(" from ")?.1, words)))
        .collect();
    if files.iter().any(|(_, words)| words.starts_with("Failure writing output to destination")) {
        return Why::NotWritten;
    }
    let mut servers: Vec<String> = vec![];
    for (server, words) in files {
        let Some(name) = not_reached(server, words) else { return Why::Download };
        if !servers.iter().any(|s| s == name) {
            servers.push(name.to_string());
        }
    }
    if servers.is_empty() {
        Why::Download
    } else {
        Why::NotReached(servers)
    }
}

/// The server that was not reached, when curl's words about a file say that one was not. `Connection timeout after N ms` is a
/// server, or a name server, that never answered. `Connection timed out after N milliseconds` is none of these: that server was
/// connected to and then went silent (libcurl 8.24.0, cf-ip-happy.c and multi.c).
fn not_reached<'a>(server: &'a str, words: &'a str) -> Option<&'a str> {
    let named = words.strip_prefix("Could not resolve host: ").or_else(|| words.strip_prefix("Failed to connect to "));
    match named.and_then(|n| n.split(' ').next()) {
        // after a redirect it is not the one pacman names, which answered (a timeout names none: there it stays pacman's)
        Some(name) if !words.contains(" over proxy ") => Some(name.rsplit_once(':').map_or(name, |(host, _port)| host)),
        Some(_) => Some(server),
        None => ["Could not resolve proxy: ", "Connection timeout after "].iter().any(|w| words.starts_with(w)).then_some(server),
    }
}

/// Whether `flatpak install` failed only because the remote is not there: then why it could not be added is the reason.
pub fn no_remote(stderr: &str) -> bool {
    stderr.contains("No remote refs found for ")
}

/// Why a `flatpak install` or `flatpak remote-add` failed, from its standard error.
pub fn flatpak(stderr: &str) -> Why {
    // its last error, which may go on over the next lines; a "Warning: " before it did not stop it
    let lines: Vec<&str> = stderr.lines().collect();
    let Some(from) = lines.iter().rposition(|l| is_error(l)) else { return Why::Unknown };
    let error = lines[from..].join("\n");
    let said = |texts: &[&str]| texts.iter().any(|t| error.contains(t));
    if said(&["No space left on device", "Not enough disk space"]) {
        Why::DiskFull
    } else if said(&["Can't check signature: ", "BAD signature from ", "but no signatures found", "but no summary signatures found"]) {
        Why::Signature
    } else if said(&["While fetching ", "Can't load uri "]) {
        // "While fetching ADDRESS: [N] ...", curl's number: 5 a proxy's name, 6 a server's name, 7 the connection. Not 28:
        // flatpak has the same words for a server that never answered and for one that went silent once connected
        match error.split_once("While fetching ").and_then(|(_, rest)| rest.split_once(": [")) {
            Some((address, n)) if ["5] ", "6] ", "7] "].iter().any(|c| n.starts_with(c)) => Why::NotReached(vec![server_of(address)]),
            _ => Why::Download,
        }
    } else {
        Why::Unknown
    }
}

/// `error: ` (both programs) or `Error: ` (flatpak, for one part of an app).
fn is_error(line: &str) -> bool {
    line.starts_with("error: ") || line.starts_with("Error: ")
}

/// The program's last lines about its failure, for the log: from its standard error, and before them what pacman says of it on
/// standard output only (which packages conflict, which file is damaged). The last error is among them, however many lines
/// follow it (a conflict names every file).
pub fn last_lines(r: &Output) -> Vec<String> {
    let names = [" are in conflict", " is corrupted (", ":: unable to satisfy dependency ", " breaks dependency "];
    let named =
        r.stdout.lines().filter(|l| l.starts_with(":: ") && !l.trim_end().ends_with("[y/N]") && names.iter().any(|n| l.contains(n)));
    let lines: Vec<&str> = named.chain(r.stderr.lines()).filter(|l| !l.trim().is_empty()).collect();
    let mut from = lines.len().saturating_sub(LINES);
    let mut kept = vec![];
    if let Some(error) = lines.iter().rposition(|l| is_error(l)).filter(|e| *e < from) {
        kept.push(lines[error]);
        from += 1;
    }
    kept.extend(&lines[from..]);
    kept.into_iter().map(for_the_log).collect()
}

/// A line of a program as the log takes it: no control characters, no name, password or query in an address (a mirror's or a
/// proxy's may hold a secret, and every account can read the log), and its middle left out when it is long (the cause is at
/// its end).
fn for_the_log(line: &str) -> String {
    let plain: String = line.trim().chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let words: Vec<String> = plain.split(' ').map(without_secrets).collect();
    let line = words.join(" ");
    if line.chars().count() <= CHARS {
        return line;
    }
    let half = (CHARS - 5) / 2;
    format!("{} ... {}", line.chars().take(half).collect::<String>(), tail_chars(&line, half))
}

/// A word with every address in it (there may be two, `'https://a/x','https://b/y'`) up to the first query.
fn without_secrets(word: &str) -> String {
    let mut parts = word.split("://");
    let mut kept = parts.next().unwrap_or("").to_string();
    for part in parts {
        let server = &part[..part.find(['/', '?', '#']).unwrap_or(part.len())];
        // no '@' yet, no IPv6 address, and no port after the ':': a password with a '/' or '?' of its own, which ends at a later '@'
        let odd = !server.starts_with('[')
            && !server.contains('@')
            && server.split_once(':').is_some_and(|(_, port)| port.contains(|c: char| !c.is_ascii_digit()));
        let secret = if odd { part } else { server }.rfind('@').map_or(0, |at| at + 1);
        let address = &part[secret..];
        let plain = address.split(['?', '#']).next().unwrap_or("");
        kept = format!("{kept}://{plain}");
        if plain.len() < address.len() {
            break; // what follows may be the query's
        }
    }
    kept
}

/// The server's name in an address, with its port when it has one.
fn server_of(address: &str) -> String {
    let plain = without_secrets(address);
    plain.split('/').nth(2).unwrap_or(&plain).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unreached(servers: &[&str]) -> Why {
        Why::NotReached(servers.iter().map(|s| s.to_string()).collect())
    }

    /// What pacman 7.1.0 wrote on standard error, output in a pipe (made-up packages and mirrors).
    #[test]
    fn what_pacman_says_about_a_failure() {
        for (stderr, why) in [
            // CheckSpace: before the download, and before the changes (the download already in the cache)
            (
                "error: Partition /mnt too full: 7938 blocks needed, 5117 blocks free\nerror: failed to commit transaction (not enough free disk space)\n",
                Why::DiskFull,
            ),
            (
                "error: Partition /mnt too full: 7937 blocks needed, 5120 blocks free\nerror: not enough free disk space\nerror: failed to commit transaction (not enough free disk space)\n",
                Why::DiskFull,
            ),
            // a full disk met while downloading a list or a package, and while unpacking (no CheckSpace)
            (
                "error: failed retrieving file 'made.db' from 127.0.0.1:8081 : Failure writing output to destination, passed 16384 returned 8192\nerror: failed to synchronize all databases (download library error)\n",
                Why::NotWritten,
            ),
            // the same with a dead mirror before it: the disk is what stopped it
            (
                "error: failed retrieving file 'good.db' from dead.invalid : Could not resolve host: dead.invalid\nerror: failed retrieving file 'big-1-1-any.pkg.tar.zst' from 127.0.0.1:8080 : Failure writing output to destination, passed 16384 returned 10064\nerror: failed to commit transaction (download library error)\n",
                Why::NotWritten,
            ),
            (
                "error: could not extract /usr/share/big/data (Write failed)\nerror: problem occurred while installing big\nerror: could not commit transaction\nerror: failed to commit transaction (transaction aborted)\n",
                Why::NotWritten,
            ),
            // signatures: another file's, a key not trusted, a key the keyring lacks (two endings), a list's
            (
                "error: wrongsig: signature from \"Made Up <a@x.invalid>\" is invalid\nerror: failed to commit transaction (invalid or corrupted package (PGP signature))\n",
                Why::Signature,
            ),
            (
                "error: alpha: signature from \"Made Up <a@x.invalid>\" is unknown trust\nerror: failed to commit transaction (invalid or corrupted package (PGP signature))\n",
                Why::Signature,
            ),
            (
                "error: key \"CC56AF330AB3B2BA\" could not be looked up remotely\nerror: required key missing from keyring\nerror: failed to commit transaction (unexpected error)\n",
                Why::Signature,
            ),
            (
                "error: keyring is not writable\nerror: required key missing from keyring\nerror: failed to commit transaction (could not find or read file)\n",
                Why::Signature,
            ),
            (
                "error: made: signature from \"Made Up <a@x.invalid>\" is invalid\nerror: failed to synchronize all databases (invalid or corrupted database (PGP signature))\n",
                Why::Signature,
            ),
            (
                "error: made: signature from \"Made Up <a@x.invalid>\" is invalid\nerror: database 'made' is not valid (invalid or corrupted database (PGP signature))\n",
                Why::Signature,
            ),
            // conflicts
            (
                "error: unresolvable package conflicts detected\nerror: failed to prepare transaction (conflicting dependencies)\n",
                Why::Conflict,
            ),
            (
                "error: failed to commit transaction (conflicting files)\nfileb: /usr/share/shared exists in filesystem (owned by filea)\n",
                Why::FileConflict,
            ),
            // a server's name that cannot be looked up, one not connected to (over IPv6 too), no proxy
            (
                "error: failed retrieving file 'made.db' from mirror-one.invalid : Could not resolve host: mirror-one.invalid\nwarning: fatal error from mirror-one.invalid, skipping for the remainder of this transaction\nerror: failed retrieving file 'made.db' from mirror-two.invalid : Could not resolve host: mirror-two.invalid\nwarning: fatal error from mirror-two.invalid, skipping for the remainder of this transaction\nerror: failed to synchronize all databases (invalid url for server)\n",
                unreached(&["mirror-one.invalid", "mirror-two.invalid"]),
            ),
            (
                "error: failed retrieving file 'alpha-1-1-any.pkg.tar.zst' from 192.0.2.1 : Failed to connect to 192.0.2.1:80 after 0 ms: Could not connect to server\nwarning: failed to retrieve some files\nerror: failed to commit transaction (download library error)\n",
                unreached(&["192.0.2.1"]),
            ),
            (
                "error: failed retrieving file 'other.db' from [::1]:9 : Failed to connect to ::1:9 after 0 ms: Could not connect to server\nerror: failed to synchronize all databases (download library error)\n",
                unreached(&["::1"]),
            ),
            (
                "error: failed retrieving file 'alpha-1-1-any.pkg.tar.zst' from 127.0.0.1:8080 : Could not resolve proxy: proxy.invalid\nwarning: failed to retrieve some files\nerror: failed to commit transaction (download library error)\n",
                unreached(&["127.0.0.1:8080"]),
            ),
            (
                "error: failed retrieving file 'other.db' from mirror.invalid : Failed to connect to 127.0.0.1:9 over proxy 127.0.0.1 after 0 ms: Could not connect to server\nerror: failed to synchronize all databases (download library error)\n",
                unreached(&["mirror.invalid"]),
            ),
            // nothing answers: a name server that stays silent, a connection that is never taken
            (
                "error: failed retrieving file 'other.db' from mirror-a.example.org : Connection timeout after 10001 ms\nerror: failed to synchronize all databases (download library error)\n",
                unreached(&["mirror-a.example.org"]),
            ),
            (
                "error: failed retrieving file 'other.db' from 127.0.0.1:8088 : Connection timeout after 10001 ms\nerror: failed to synchronize all databases (download library error)\n",
                unreached(&["127.0.0.1:8088"]),
            ),
            // the server answered with a redirect to one that is not there
            (
                "error: failed retrieving file 'other.db' from 127.0.0.1:8080 : Could not resolve host: gone.invalid\nwarning: fatal error from 127.0.0.1:8080, skipping for the remainder of this transaction\nerror: failed to synchronize all databases (invalid url for server)\n",
                unreached(&["gone.invalid"]),
            ),
            // two lists from one server: named once
            (
                "error: failed retrieving file 'a.db' from 127.0.0.1:9 : Failed to connect to 127.0.0.1:9 after 0 ms: Could not connect to server\nerror: failed retrieving file 'b.db' from 127.0.0.1:9 : Failed to connect to 127.0.0.1:9 after 0 ms: Could not connect to server\nerror: failed to synchronize all databases (download library error)\n",
                unreached(&["127.0.0.1"]),
            ),
            // a server was reached: a file gone, a download cut off, one that stands still, a server that does not speak TLS, one
            // that takes the connection and never answers the TLS handshake
            (
                "error: failed retrieving file 'gone-1-1-any.pkg.tar.zst' from 127.0.0.1:8080 : The requested URL returned error: 404\nwarning: failed to retrieve some files\nerror: failed to commit transaction (failed to retrieve some files)\n",
                Why::Download,
            ),
            (
                "error: failed retrieving file 'made.db' from 127.0.0.1:8090 : end of response with 999996 bytes missing\nerror: failed to synchronize all databases (download library error)\n",
                Why::Download,
            ),
            (
                "error: failed retrieving file 'alpha-1-1-any.pkg.tar.zst' from 127.0.0.1:8093 : Operation too slow. Less than 1 bytes/sec transferred the last 10 seconds\nwarning: failed to retrieve some files\nerror: failed to commit transaction (download library error)\n",
                Why::Download,
            ),
            (
                "error: failed retrieving file 'made.db' from 127.0.0.1:8080 : TLS connect error: error:0A00010B:SSL routines::wrong version number\nerror: failed to synchronize all databases (download library error)\n",
                Why::Download,
            ),
            (
                "error: failed retrieving file 'other.db' from 127.0.0.1:8443 : Connection timed out after 10001 milliseconds\nerror: failed to synchronize all databases (download library error)\n",
                Why::Download,
            ),
            // none of these: not guessed
            ("error: target not found: notthere\n", Why::Unknown),
            (
                "error: alpha: signature format error\nerror: failed to commit transaction (invalid or corrupted package (checksum))\n",
                Why::Unknown,
            ),
            (
                "warning: cannot resolve \"nothing-has-this\", a dependency of \"needy\"\nerror: failed to prepare transaction (could not satisfy dependencies)\n",
                Why::Unknown,
            ),
            (
                "error: failed to init transaction (unable to lock database)\nerror: could not lock database: File exists\n  if you're sure a package manager is not already\n  running, you can remove /var/lib/pacman/db.lck\n",
                Why::Unknown,
            ),
            ("", Why::Unknown),
        ] {
            assert_eq!(pacman(stderr), why, "{stderr}");
        }
    }

    /// A mirror that is not reached is not the reason (put together from pacman's lines) when another answered without the
    /// file, or when the packages came and then conflicted.
    #[test]
    fn a_dead_mirror_is_not_always_the_reason() {
        let dead = "error: failed retrieving file 'a-1-1-any.pkg.tar.zst' from mirror-one.invalid : Could not resolve host: mirror-one.invalid\nwarning: fatal error from mirror-one.invalid, skipping for the remainder of this transaction\n";
        let gone = "error: failed retrieving file 'a-1-1-any.pkg.tar.zst' from 127.0.0.1:8080 : The requested URL returned error: 404\nwarning: failed to retrieve some files\nerror: failed to commit transaction (failed to retrieve some files)\n";
        assert_eq!(pacman(&format!("{dead}{gone}")), Why::Download);
        assert_eq!(pacman(&format!("{dead}error: failed to commit transaction (conflicting files)\n")), Why::FileConflict);
    }

    /// The servers that were not reached are named, a few of them, and nothing is said about the internet: pacman wrote these
    /// words (captured) while the only other repository's server answered, which it says nowhere on standard error.
    #[test]
    fn the_servers_that_were_not_reached_are_named() {
        let one_down = "error: failed retrieving file 'other.db' from gone.invalid : Could not resolve host: gone.invalid\nwarning: fatal error from gone.invalid, skipping for the remainder of this transaction\nerror: failed to synchronize all databases (invalid url for server)\n";
        assert_eq!(pacman(one_down).sentence("pacman"), "couldn't reach the download server gone.invalid");
        for (servers, named) in [
            (&["a", "b"][..], "couldn't reach the download servers a and b"),
            (&["a", "b", "c"], "couldn't reach the download servers a, b, and c"),
            (&["a", "b", "c", "d", "e"], "couldn't reach the download servers a, b, c, and 2 more"),
        ] {
            assert_eq!(unreached(servers).sentence("pacman"), named);
        }
    }

    /// What flatpak 1.18.6 wrote on standard error, output in a pipe (a made-up remote).
    #[test]
    fn what_flatpak_says_about_a_failure() {
        for (stderr, why) in [
            (
                "Error: Failed to install org.example.Platform: Not enough disk space to complete this operation\n",
                Why::DiskFull,
            ),
            (
                "Error: Failed to install org.example.Platform: While pulling runtime/org.example.Platform/x86_64/1 from remote hub: No space left on device\n",
                Why::DiskFull,
            ),
            (
                "error: Unable to create repository at /mnt/fl2/repo (Creating repo: fallocate: No space left on device)\n",
                Why::DiskFull,
            ),
            (
                "error: Unable to load summary from remote hub: Signature made Tue Dec 22 13:09:46 2026 using EdDSA key ID 15C5983ADB60C162\nCan't check signature: public key not found\n",
                Why::Signature,
            ),
            (
                "Error: Failed to install org.example.App: While pulling app/org.example.App/x86_64/master from remote hub: Commit 41230f1c: Signature made Wed Dec 31 17:00:00 1969 using [unknown name] key ID 15C5983ADB60C162\nBAD signature from \"Made Up <a@x.invalid>\"\nPrimary key ID 15C5983ADB60C162\n",
                Why::Signature,
            ),
            (
                "Error: Failed to install org.example.App: While pulling app/org.example.App/x86_64/master from remote hub: Commit 41230f1c: GPG verification enabled, but no signatures found (use gpg-verify=false in remote config to disable)\n",
                Why::Signature,
            ),
            (
                "error: Unable to load summary from remote hub: GPG verification enabled, but no summary signatures found (use gpg-verify-summary=false in remote config to disable)\n",
                Why::Signature,
            ),
            (
                "error: Can't load uri https://hub.invalid/ok.flatpakrepo: While fetching https://hub.invalid/ok.flatpakrepo: [6] Could not resolve hostname\n\n",
                unreached(&["hub.invalid"]),
            ),
            (
                "error: Can't load uri http://hub.invalid/hub.flatpakrepo: While fetching http://hub.invalid/hub.flatpakrepo: [5] Could not resolve proxy name\n\n",
                unreached(&["hub.invalid"]),
            ),
            (
                "error: Unable to load summary from remote hub: While fetching http://127.0.0.1:9/summary.idx: [7] Could not connect to server\n",
                unreached(&["127.0.0.1:9"]),
            ),
            (
                "error: Can't load uri http://127.0.0.1:8080/no.flatpakrepo: Server returned status 404\n\n",
                Why::Download,
            ),
            // the same words when the connection was never taken, and when the TLS handshake was never answered: not guessed
            (
                "error: Can't load uri http://127.0.0.1:8088/hub.flatpakrepo: While fetching http://127.0.0.1:8088/hub.flatpakrepo: [28] Timeout was reached\n\n",
                Why::Download,
            ),
            (
                "error: Can't load uri https://127.0.0.1:8443/hub.flatpakrepo: While fetching https://127.0.0.1:8443/hub.flatpakrepo: [28] Timeout was reached\n\n",
                Why::Download,
            ),
            (
                "Error: Failed to install org.example.Platform: While pulling runtime/org.example.Platform/x86_64/1 from remote hub: While fetching http://127.0.0.1:8101/objects/e0/b52e.commitmeta: [18] Transferred a partial file\n",
                Why::Download,
            ),
            // a warning did not stop it
            (
                "Warning: Could not update extra metadata for 'hub': While fetching http://hub.invalid/repo/summary.idx: [6] Could not resolve hostname\nerror: Nothing matches org.example.None in remote hub\n",
                Why::Unknown,
            ),
            ("error: No remote refs found for ‘hub’\n", Why::Unknown),
            ("", Why::Unknown),
        ] {
            assert_eq!(flatpak(stderr), why, "{stderr}");
        }
        assert!(
            no_remote("error: No remote refs found for ‘hub’\n") && !no_remote("error: Nothing matches org.example.None in remote hub\n")
        );
    }

    #[test]
    fn the_logs_lines_are_few_short_and_without_secrets() {
        let said = |stdout: &str, stderr: &str| last_lines(&Output { code: 1, stdout: stdout.into(), stderr: stderr.into() });
        // which packages conflict is on standard output only
        assert_eq!(
            said(
                "resolving dependencies...\n:: a-1-1 and b-1-1 are in conflict. Remove b? [y/N] \n:: a-1-1 and b-1-1 are in conflict\n",
                "error: unresolvable package conflicts detected\n\nerror: failed to prepare transaction (conflicting dependencies)\n"
            ),
            [
                ":: a-1-1 and b-1-1 are in conflict",
                "error: unresolvable package conflicts detected",
                "error: failed to prepare transaction (conflicting dependencies)",
            ]
        );
        // five hundred files: the error itself, then the last ones
        let files: String = (0..500).map(|i| format!("b: /usr/share/{i} exists in filesystem\n")).collect();
        let lines = said("", &format!("warning: x\nerror: failed to commit transaction (conflicting files)\n{files}"));
        assert_eq!(lines.len(), LINES);
        assert_eq!(lines[0], "error: failed to commit transaction (conflicting files)");
        assert_eq!(
            (lines[1].as_str(), lines[7].as_str()),
            ("b: /usr/share/493 exists in filesystem", "b: /usr/share/499 exists in filesystem")
        );
        // a long line keeps its beginning and its end, the cause
        let long = said("", &format!("error: While fetching {}é: [7] Could not connect to server\n", "x".repeat(5000)));
        assert!(long[0].chars().count() <= CHARS, "{}", long[0]);
        assert!(long[0].starts_with("error: While fetching xxx") && long[0].ends_with("é: [7] Could not connect to server"), "{long:?}");
        // addresses without a name, password or query; no control characters
        assert_eq!(
            said("", "error: \u{1b}[1mwhile fetching https://me:s3cret@mirror.invalid:8443/a/b.db?token=s3cret, from http://s3cret@proxy.invalid\n"),
            ["error:  [1mwhile fetching https://mirror.invalid:8443/a/b.db from http://proxy.invalid"]
        );
        for (word, plain) in [
            // two addresses in one word
            ("'https://me:s3cret@h.invalid/x','https://me:s3cret@g.invalid/y'", "'https://h.invalid/x','https://g.invalid/y'"),
            // a password with a '/' or '?' of its own
            ("https://me:s3/cret@h.invalid/x", "https://h.invalid/x"),
            ("https://me:s3?cret@h.invalid/x?token=s3cret", "https://h.invalid/x"),
            // an address in a query goes with it, and an '@' in a query or a path is no password's end
            ("https://h.invalid/x?from=https://g.invalid/y&token=s3cret", "https://h.invalid/x"),
            ("https://me:s3cret@h.invalid/x?mail=a@b.invalid&token=s3cret", "https://h.invalid/x"),
            ("https://h.invalid:8443/pkg@1.zst", "https://h.invalid:8443/pkg@1.zst"),
            ("https://[::1]:8443/pkg@1.zst", "https://[::1]:8443/pkg@1.zst"),
            ("https://me:s3cret@[::1]?m=a@b&token=s3cret", "https://[::1]"),
        ] {
            assert_eq!(said("", &format!("error: {word}\n")), [format!("error: {plain}")]);
        }
        assert!(said("", "").is_empty());
    }
}
