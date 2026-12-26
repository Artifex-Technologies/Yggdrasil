#!/bin/bash
# What the yggdrasil-wallpapers package holds (YGG-597): its recipe's package() run on a made-up root puts every picture, its
# text file and its day file, and nothing else, where the lists look for built-in pictures, readable by everybody.
#
#   tests/pkgbuilds/wallpapers.sh        exit 0 passed, 1 failed
set -u
repo=$(cd "$(dirname "$0")/../.." && pwd)
W=$(mktemp -d)
trap 'rm -rf "$W"' EXIT
(
    # shellcheck disable=SC2034  # the recipe reads them
    startdir=$repo/packages/pkgbuilds/yggdrasil-wallpapers pkgdir=$W/root
    umask 077
    # shellcheck source=SCRIPTDIR/../../packages/pkgbuilds/yggdrasil-wallpapers/PKGBUILD
    source "$startdir/PKGBUILD" && package
) || { echo "FAIL  the recipe does not run"; exit 1; }
names="fushimi hilltown himeji ine kodama kurama miho tatebayashi togakushi tono yakushima yuki"
for name in $names; do
    printf '644 ./usr/share/yggdrasil/wallpapers/%s\n' "$name.png" "$name.txt" "$name.day"
done | sort > "$W/wanted"
(cd "$W/root" && find . -type f -printf '%m %p\n' -o ! -type d -printf 'no plain file: %p\n') | sort > "$W/there"
diff "$W/wanted" "$W/there" || { echo "FAIL  the package holds other files (< wanted, > there)"; exit 1; }
(cd "$repo/packages/wallpapers" && for file in *; do cmp "$file" "$W/root/usr/share/yggdrasil/wallpapers/$file" || exit 1; done) ||
    { echo "FAIL  a file of the folder is not in the package as it is"; exit 1; }
echo "wallpapers.sh: passed"
