# yggdrasil-sarina

Sarina's own window on Yggdrasil (Rust, egui, yggdrasil-ui), named "Sarina" in the app menu. It talks only to Sarina's local
interface, the socket `$XDG_RUNTIME_DIR/labyrinth-sarina/app.sock` served by `sarina app-host` (protocol 1.0, one JSON object per
line; Sarina's docs/CONTRACTS.md, "The app host"), never a network port. Every field it reads or sends is in `src/proto.rs`.

- **The conversation**: one ongoing conversation, the one Sarina has open (when Sarina's host has none open yet, the newest
  saved one, which is the one Sarina's next run continues). Sarina's text streams in; an answer the core
  corrects or takes back is swapped in place, with a small note; each tool call folds open to its output; checks, cautions and
  errors show as small notes. Enter sends, Shift + Enter starts a new line, Stop ends what Sarina is doing.
- **Approval cards**, in the conversation: what Sarina wants to do, with the text exactly as it would be sent. Hidden
  characters (control and format characters, the marks that turn text around) are written out as `\u{202e}` and the card says
  so; every other text from Sarina (tool names, paths, summaries, risk, the conversations list, memory, tiers) is drawn
  the same way. The main answer (Allow once, Approve) is filled with the accent, the others are framed; Tab reaches each, Space
  or a click answers, and Enter never does, so an Enter meant for the message box cannot answer a card. A card's answers take
  no press for 0.7 seconds after the card is first drawn, and again after the window gains focus or is shown again while a
  card is open (drawn dimmed until then; the time is the window's own, never the host's), so a click or key meant for
  something else cannot land on "Allow once" in the moment a run brings the card. The call a card asks about reads
  "[waiting for your answer]" while the card is open, and "[running]" only once it is allowed. The buttons are the host's own answers and never more: Allow once and Deny; "Allow for the rest of this task" only when
  Sarina's host offers it, for a file write inside the workspace; Approve, Send back (with a reason) or Reject for a plan.
  A card left unanswered is denied by Sarina after its time. The window never asks for a password: a step that needs one goes
  through the system's own sign-in dialog.
- **Conversations** (left): the open one pinned under Now, the rest under Earlier; search, continue one (the next message
  goes to it); spoken conversations are marked "(voice)". An X shows on a row under the pointer or with the keyboard and
  deletes that conversation with its notes, after asking. Deleting the one Sarina has open leaves an empty window, and the
  next message begins a new conversation. What Sarina refuses (a run is using it, its file is not this account's own) is
  said in the window.
- **The folder Sarina works in** is named under the message field. In the home folder, where Sarina's host offers no "Allow for
  the rest of this task", the line says that every change to a file is asked, and why.
- **Memory**: Sarina's notes, and what Sarina proposes to remember, each kept or dropped (To review).
  - **Map**: the notes as stars on a tree that is made of nothing but their connections. Every note has a fibre that runs from it
    along its folder's branch and down the trunk into a root, so the tree grows with the notes: a few are a slim sapling, a
    thousand a thick trunk with a full crown. (Over 420 notes the picture has a fibre for every second, third and so on, and
    the others hang on their twigs.) Each main folder is a branch with a color of its own, the oldest notes stand inside. A
    star is larger the more links it has and brighter the newer it is; links run along the branches. Drag to turn the tree,
    scroll or pinch to zoom, hold Shift (or use two fingers) to move it; with the keyboard the arrows, Shift + arrows, + and −,
    and Home for the whole tree. Pointing at a star lights what it is linked with, a click opens the note beside the map. The
    tree is the same each time for the same notes. The notes Sarina looks at for an answer glow in gold down to the roots, and are named above
    the map. It stands in the dark in the light style too, as it is made of light.
  - **List**: the same notes by folder, for the keyboard and for screen readers.
  - Search (Ctrl + F) finds notes by title, folder and tag; the others grow dim on the map, and Enter opens the first one.
  - A note is shown as its text, with what it links to and what links to it. A `[[link]]` in the text opens that note; one that
    no note answers to is dim.
  - **Edit** changes the note's text as it stands in the file, plain Markdown. Save (Ctrl + S) writes it through Sarina's host,
    which keeps the text before and the one after in the vault's history. When the note was changed meanwhile, by Sarina or in
    another program, nothing is written: the window shows the new text and asks which one stays. Nothing typed is dropped without
    a question. Notes that Sarina's programs never change (`Home.md`, `Persona.md`, `Playbooks/`), and notes that are not shown
    whole, have no Edit.
  - **Open in Notes** opens the file in Saga, when Saga is installed. The vault stays a folder of Markdown files that any editor
    reads.
- **Tiers**: the access tier in force and each compute tier's state, read only. Nothing here changes what Sarina may do.

The host's hello lists the ops it answers (`ops`). Memory and Tiers are in the sidebar only when their op is listed, Keep and
Drop only with `memory_review`, the notes only with `notes` (without it Memory is the review list alone), Edit only with `note_save`, the X only with `session_delete` (hosts from before 2026-12-11 do not have it); what is not
offered is not shown at all, and nothing is asked of the host that it did not list. Protocol 1.0 has no op for installed
add-ons, so the window shows none.

The socket is only ever the one in this account's runtime folder: when `XDG_RUNTIME_DIR` is unset, not absolute or not owned
by this account, the window says so and tries nothing. Before a word is written, the process at the socket's other end must run
as this account (SO_PEERCRED), and its hello must name itself `sarina`. A message longer than the 1 MiB the host takes in a line
is not sent, and the window says so. Nothing from Sarina is run, and only one thing is used as a path: the file of the note that is
open, handed to Saga when the person clicks Open in Notes.

Every line from Sarina is read in pieces up to one cap, 16 MiB (`proto::MAX_LINE`): the host's own bound on an answer, so no
answer passes it (a longer one comes as `too_large`, with its request's id, and the window says the conversation is too long to
show). Sarina bounds no event line yet (Sarina's row SAR-182), so an event can: that line is not read on and costs no more memory than
the cap. The window shows a calm notice, makes the link again at once and asks for the events after the skipped one (`events`
with `after` = its seq; it can only be the event right after the last one shown, as events come in order), so it is not fetched
again; skipping it counts as a missed event, so the state and the open conversation are read again once, and a skipped answer or
tool output shows from the saved conversation.

What the window has not taken yet is bounded as well (`client::MAX_UNREAD_BYTES`, 16 MiB of lines as they came, and
`MAX_UNREAD_LINES`, 4,000): past either the reader thread waits, and with it Sarina's host once the socket is full, until the window
takes what is there. So a host that sends faster than the window draws, or a window that does not draw for a while, holds no more
than that and the one line the reader has in hand (counted as sent; read in, lines made of very many small values take more memory). Sarina's host lets a client go that takes no line for 10 seconds; the
window then connects again as after any dropped connection and follows the events after the last one it showed.

While the security monitor has contained Sarina (the lock its integration names, `contained`: Heimdall's `/etc/heimdall/contained`),
Sarina cannot start. The window then says so with the lock's reason instead of a lost connection, and its button opens Settings >
Security, where the release is. It looks again every 5 seconds without drawing anything, so it is connected soon after the release.

When Sarina is not running, the window says so calmly and connects once Sarina is there: it tries again after 2 seconds, then
waits twice as long each time up to a minute, without drawing anything, and at once on Try again. A host that speaks another major
version of the interface is not used; the window says why. A host that turns the window away before its hello (too many windows
at once) is tried again like a missing one. After a dropped connection it follows the events after the last one it showed, so
nothing is shown twice; when some already left the host's ring (`missed`, `resync`) the window reads the state and the
conversation again (after the run in progress ends, if one is going; a message sent whose run's start has not come counts as
one, and if the state read again shows no run, that run is over). `sessions_changed` reads the conversations list again.

Light: a reader thread wakes the window only when a line arrives from Sarina; while nothing happens nothing is drawn. The notes are
asked for when Memory is first opened, in parts, and after that only what changed. The map is one mesh: with 5,000 notes a frame
takes about 1.2 ms of the processor before the graphics card has it, and the tree turns at about 50 frames a second or more on a
desktop PC that draws without one. With Reduce motion the view jumps instead of gliding.

    yggdrasil-sarina          the window (running it again closes it)
    yggdrasil-sarina --demo   with the demo feature only: the window on a stand-in host with a made-up run waiting on a card
    yggdrasil-sarina --demo notes [HOW MANY]   the same on the page Memory, with a run that looks at made-up notes

## Tests

    cargo test

The stand-in host and `--demo` are behind the crate's `demo` feature: `cargo test` turns it on (the crate is its own
dev-dependency with the feature), `scripts/screenshots.sh` builds with `--features demo`, and the package never has it (its
PKGBUILD refuses a program that holds the demo).

`src/standin.rs` is a stand-in host that speaks the same protocol 1.0 as `sarina app-host` (the hello and its refusals, the fourteen
ops, ids and `"id": null` only for a line it cannot use, the error codes, `conflict` for every answer to a card after the first,
`too_large` with the request's id, the ring with `missed` and `resync`, `sessions_changed` with `run_id` "", at most 8 clients
and 1 MiB a line, no bound on an event line) and plays scripted runs (a file read and a card before
`cargo build`, an answer replaced by a corrected one, an error, a card whose path holds a hidden character). `tests/standin.rs`
drives the app's state against it over a real socket in a runtime folder of its own: a card answered and denied, a replaced
answer, an error, Stop, a missing host that comes later (and wakes nothing while missing), a dropped link that resumes after
its last event, a run already waiting when the window opens, a host of another major version, the lists, a conversation deleted or refused, a host whose hello
lists none of the optional ops (nothing else is asked of it), a host that sends 64 MiB while the window takes nothing (it is
stopped at the bound, and every line comes once the window takes them), the window closed and the link dropped while the
reader waits, a line past the cap (the link drops on it), an event past the cap
(a calm notice, the link made again once, the events after it with no second fetch, the state and conversation read again
once), events that left the ring, `sessions_changed`, a host with no conversation open, something at the socket that is not
Sarina, a host that turns the window away, a message too long to send, and a card answered twice (`conflict`).

`tests/frames.rs` replays real lines of Sarina's own host (`tests/fixtures/app-host-1.0-*.txt`, recorded from `sarina app-host`
at Sarina main commit df8fb77; the files say how) into the app's state: every line is read, and the recorded answers and events
drive a saved conversation, a `/help` run, a write allowed for the task, a command denied, a plan rejected, a streamed answer
and a run stopped while its card waits; the recorded error answers (`conflict` for a second card answer, `too_large` with its
id, `"id": null` only for lines the host could not use) are read as the contract says. `tests/app_host.rs` runs the app against a real `sarina app-host` when
`YGG_SARINA_APP_HOST` names a `sarina-rs` built with Sarina's `testhook` feature (in folders of its own, with no model);
without it the test says so and passes. The window's own tests
check that every control has a name for screen readers, that Enter never answers a card while Tab reaches Deny and Space
answers, that a card takes no click or key in the moment it appears or 300 ms later but one answer after 700 ms (and again
after focus comes back), that a call waiting on its card says so, that each view and the delete X show only with their op, and that no text from the host is drawn with a hidden
character in it.

## Known limitations

- Installed add-ons are not an op of protocol 1.0, so the window does not show them.
- An event line longer than 16 MiB (possible until Sarina's SAR-182 bounds events) is skipped with a notice; what it carried
  shows once the saved conversation is read again.
- Spoken conversations appear in the list when the host says a conversation was saved (`sessions_changed`), when the window
  connects and after each run; a spoken turn is not shown while it is spoken.
