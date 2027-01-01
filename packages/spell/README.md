# yggdrasil-spell

Yggdrasil's spelling library and command. It checks words against the Hunspell dictionaries installed on the system (one package per
language: Settings > Keyboard > Spelling and languages adds and removes them), in every language you have switched on at once, and
keeps **one word list** that all your apps share.

- **Engine:** [spellbook](https://github.com/helix-editor/spellbook) (pure Rust, Hunspell-compatible, MPL-2.0). Old dictionaries
  that are not UTF-8 are converted with glibc's `iconv` when they load.
- **Your languages:** `~/.config/yggdrasil/spell.conf` (`languages = en_US, de_DE`). A word is right when any of them knows it.
- **Your words:** `~/.local/share/yggdrasil/spell/words.txt` (each word with the apps it came from) and `removed.txt` (words you
  took out, so they stay out everywhere).
- **The apps' lists, kept in step** by `yggdrasil-spell watch` (the user service `yggdrasil-spell.service`, in people's accounts only, not in system accounts such as the login screen's):
  GTK apps through enchant (`~/.config/enchant/<language>.dic`), Firefox (`persdict.dat` in each profile), and every Chromium
  browser and Electron app (`Custom Dictionary.txt` in each profile, with the checksum line Chromium expects). Apps are found by
  what is on disk, so a newly installed Electron app joins by itself. A browser reads its list when it starts.
  The watch waits for a change to one of these lists, your words or `spell.conf`, and takes it up within seconds, also one that
  comes while it reads the lists. Nothing else in those folders starts it, and nor does what it writes itself. Once an hour it looks
  anyway: a newly installed app, a new dictionary or a word newly shared by the computer joins then, or with the next change.
  A word pack that is on is written to these lists too, and leaves them when it is switched off: with more than half of a
  switched-off pack in an app's list, its words there are the pack's (also when a browser that ran all the time writes them back
  from memory). Fewer are words somebody added in that app, and join the user's own.
- **Shared by the computer:** `/var/lib/yggdrasil/spell/global.txt`. A word gets there when **two accounts offer it, or an
  administrator approves it** (`src/global.rs`):
  - Each account offers the words it added itself (spell.conf `share = yes`, the default; Settings > Keyboard > Spelling and
    languages > Offer your words) to `/var/lib/yggdrasil/spell/offered/<uid>.txt`. That folder is like /tmp: anyone may create
    their own file, nobody else can list or read it, and a file counts only for the account that owns it.
  - Only plain words are offered: letters, with an apostrophe or hyphen inside, 2 to 40 of them. Never digits, links, addresses,
    or a long run with no vowel (a password typed into the wrong box).
  - The root unit `yggdrasil-spell-global.path` runs `yggdrasil-spell global merge` when an offer changes. It writes
    `global.txt` (for everyone) and `pending.txt` (words one account offered, without saying which; readable by the `wheel`
    group only).
  - Administrators choose in Settings (Share / Don't share), through `pkexec /usr/lib/yggdrasil/spell-global approve|deny WORD`
    (`src/bin/spell-global.rs`, which becomes `yggdrasil-spell global ...`; no shell runs as root between pkexec and the
    word list).
    A word denied never reaches the shared list.
  - Shared words reach every app's list like a word pack that is on, and never join an account's own list.

- **Correct as you type** (`yggdrasil-autocorrect`, off unless switched on: Settings > Keyboard > Spelling and languages >
  Correct as you type, which enables the user service). An input method (Wayland's `zwp_input_method_v2`) that never takes the
  keyboard: apps that take part in text input (GTK, Qt, Firefox, Chromium; Electron apps with `--enable-wayland-ime`) share
  the text around the cursor with it.
  - When a word has just been finished (a space or punctuation typed after it), it is replaced only when the fix is all but
    certain (`src/autocorrect.rs`):
    - the word is wrong in every switched-on language and in no word list;
    - it is 3 or more letters, all lowercase or capitalised;
    - the dictionary's first suggestion is one edit away and keeps the first letter;
    - and that suggestion is either two neighbouring letters swapped (teh, adn, thier, wrold) or the only suggestion one edit
      away. "helo" is left alone, because "hole" comes first and "hello" is one of several.
  - Backspace straight after a correction puts the typed word back, and that word is not corrected again until the input
    method starts again.
  - Never in passwords, PINs, numbers, addresses, links, names, terminals, or text an app marks hidden or sensitive; only
    right after one character was typed (not after a paste or a cursor jump).
  - The dictionary work runs on a thread of its own while the word is still being typed, so the answer is ready when the
    word ends; a word not looked at yet is left alone. Tried in a GTK text box at 35 and 80 ms a key: every slip above fixed,
    "helo" kept, undo worked. About 17 MB of memory, no CPU while idle.

Nothing here uses the network (the services run with no network at all) or writes outside your own folders, except your offer to
the shared list.

```
yggdrasil-spell check WORD...     yggdrasil-spell text "TEXT"     yggdrasil-spell languages
yggdrasil-spell words             yggdrasil-spell add WORD        yggdrasil-spell remove WORD
yggdrasil-spell sync              yggdrasil-spell watch
yggdrasil-spell global shared | pending | merge | approve WORD... | deny WORD...    (merge, approve, deny: root)
```

Still open:

- Electron apps take part in autocorrect only when started with `--enable-wayland-ime`. A switch under "Correct
  as you type" (and `yggdrasil-spell electron on|off|status`) writes it into `~/.config/electron-flags.conf` (apps on Arch's
  electron, Obsidian among them) and `code-flags.conf` (VS Code), marked as Yggdrasil's; off takes out only that line. Off by
  default: with some Electron versions the flag has caused doubled or lost keys. Not tried with VS Code and Obsidian here.

Decided against: word packs by size (SCOWL's small, medium and large English lists, sizes 35, 50 and 70). The packs stay topic
lists (tech terms, companies, gaming, names), because the English dictionaries are made from SCOWL themselves, and Arch's
packages install the large one under every name (`en_US.dic` is a link to `en_US-large.dic`). Measured with SCOWL 2020.12.07
(the last release with plain lists by size) against hunspell-en_us 2026.02.25:

- Of the medium list's 101,359 words the dictionary does not know 12,011. 11,849 of them are possessives the dictionary leaves
  out (photo's, kernel's); the other 162 are mostly odd forms (anybodies, lipsticking, anchorpeople). In 104,000 words of
  encyclopedia articles the medium list would clear 12 of 3,225 marks, the large list 77.
- Only the next size (80, 177,000 more words) would clear many marks (587 of those 3,225), but SCOWL's author calls it not
  reasonable for spell checking. Of 134,574 typos made by leaving out or swapping letters in common words, the dictionary lets
  2,722 pass. Size 80 would let 1,201 more pass (electively, indow, mae), not counting those that cspell's list of misspellings
  would take out. And every installed pack is read, even one that is switched off: a pack of the 138,000 words that are new to
  the dictionary and not possessives about doubled the time of every check command and sync.
