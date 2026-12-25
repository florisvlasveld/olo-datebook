#!/bin/sh
# Installs Datebook for Olo for this account: its program in PREFIX/bin,
# its desktop entry and its icon under PREFIX/share. PREFIX is ~/.local
# unless given. Run it from the unpacked folder:
#
#   ./install.sh [PREFIX]
#
# The program goes in under a new name first and is then renamed over the
# old one. A reminder service that is running sees that and starts itself
# again as the new one. A window that is open stays the old one until it
# is closed.
set -eu
PREFIX=${1:-$HOME/.local}
case $PREFIX in /*) ;; *) PREFIX=$(pwd)/$PREFIX ;; esac
HERE=$(cd "$(dirname "$0")" && pwd)
ID=io.github.florisvlasveld.Datebook
OLD=; [ -e "$PREFIX/bin/datebook" ] && OLD=1
mkdir -p "$PREFIX/bin" "$PREFIX/share/applications" "$PREFIX/share/icons/hicolor/scalable/apps"
cp "$HERE/bin/datebook" "$PREFIX/bin/.datebook.new"
chmod 755 "$PREFIX/bin/.datebook.new"
mv -f "$PREFIX/bin/.datebook.new" "$PREFIX/bin/datebook"
# (By its path: Olo's session has only Olo's own folder on PATH.)
sed "s|^Exec=datebook|Exec=$PREFIX/bin/datebook|" "$HERE/share/applications/$ID.desktop" > "$PREFIX/share/applications/$ID.desktop"
cp "$HERE/share/icons/hicolor/scalable/apps/$ID.svg" "$PREFIX/share/icons/hicolor/scalable/apps/$ID.svg"
echo "Datebook is installed in $PREFIX ($(cat "$HERE/BUILT-FOR" 2> /dev/null || echo 'Olo release unknown'))."
if [ -n "$OLD" ]; then
    echo "A Datebook window that is open is still the old version. Quit Datebook and start it again."
fi
echo "Start it from Deskbar's Olo menu, under Other Applications, or run datebook in Terminal."
echo "Its reminder service starts with it, and again at each login."
