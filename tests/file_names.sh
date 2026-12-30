#!/usr/bin/env bash
# Every file's name is one that Windows takes too: Icarus is built there with packages/yggdrasil-ui, and Cargo fetches the whole
# repository for that. Not allowed are < > : " | ? * \ and control characters, a dot or a space at the end of a name, a device's name
# (aux, com1, also with an ending), and two names that differ only in small and capital letters, which are one file there: also those
# of two folders, or of a file and a folder.
# With a file as its argument it reads the names there, a line each (its own test).
set -euo pipefail
export LC_ALL=C
[ $# = 0 ] || set -- "$(realpath -- "$1")"
cd "$(dirname "$0")/.."
names() { if [ $# = 1 ]; then cat "$1"; else git -c safe.directory='*' -c core.quotePath=false ls-files; fi; }

bad_names() {
    grep -E '[<>:"|?*\\[:cntrl:]]|[. ](/|$)|(^|/)([Cc][Oo][Nn]([Ii][Nn]\$|[Oo][Uu][Tt]\$)?|[Pp][Rr][Nn]|[Aa][Uu][Xx]|[Nn][Uu][Ll]|([Cc][Oo][Mm]|[Ll][Pp][Tt])([0-9]|¹|²|³)) *(\.[^/]*)?(/|$)' <<<"$1" || true
    # (every folder on the way counts as a name of its own)
    awk -F/ '{ p = ""; for (i = 1; i <= NF; i++) { p = p (i > 1 ? "/" : "") $i; if (!seen[p]++) print p } }' <<<"$1" |
        LC_ALL=C.UTF-8 awk '{ k = tolower($0); if (k in first) { print first[k]; print } else first[k] = $0 }'
}

# the check itself: each of these is found, and none of the others
for name in 'a/0000:00:02.0/vendor' 'what?.png' 'a\b' 'a "b"' 'end.' 'dir /file' 'src/aux.rs' 'NUL' 'x/com1/y' 'a/CONIN$' 'CONOUT$.txt' 'com¹.txt' 'aux .rs' $'föhn\nFÖHN' $'Read.md\nREAD.md' $'Docs/a\ndocs/b' $'notes/a\nNotes'; do
    [ -n "$(bad_names "$name")" ] || { echo "the check does not find: $name"; exit 1; }
done
fine=$'.github/a.yml\n.github/b.yml\ndocs/a.md\nsrc/docs/A.md\nconsole.rs\nsrc/auxiliary.rs\ncommon/com10.rs\nTrip plan.md\n.keep\nföhn_1+2(3).png'
[ -z "$(bad_names "$fine")" ] || { echo "the check finds what is fine: $(bad_names "$fine")"; exit 1; }

list=$(names "$@")
[ -n "$list" ] || { echo "there are no names to check"; exit 1; }
bad=$(bad_names "$list")
[ -z "$bad" ] || { printf 'Windows cannot check these out:\n%s\n' "$bad"; exit 1; }
