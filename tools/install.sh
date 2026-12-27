#!/bin/sh
# Installs Datebook for Olo for this account: its program in PREFIX/bin,
# its desktop entry and its icon under PREFIX/share. PREFIX is ~/.local
# unless given. Run it from the unpacked folder:
#
#   ./install.sh [PREFIX]
#
# Everything goes in under a new name first and is then renamed, the program
# last, so a full disk leaves the old Datebook as it was. A reminder service
# that is running sees that and starts itself again as the new one. A window
# that is open stays the old one until it is closed. (Install in the window
# itself puts the same files in place, and the window goes on as the new
# version.)
set -eu
PREFIX=${1:-$HOME/.local}
case $PREFIX in /*) ;; *) PREFIX=$(pwd)/$PREFIX ;; esac
HERE=$(cd "$(dirname "$0")" && pwd)
ID=io.github.florisvlasveld.Datebook
OLD=; [ -e "$PREFIX/bin/datebook" ] && OLD=1
mkdir -p "$PREFIX/bin" "$PREFIX/share/applications" "$PREFIX/share/icons/hicolor/scalable/apps"
# (By its path: Olo's session has only Olo's own folder on PATH.)
sed "s|^Exec=datebook|Exec=$PREFIX/bin/datebook|" "$HERE/share/applications/$ID.desktop" > "$PREFIX/share/applications/.$ID.desktop.new"
cp "$HERE/share/icons/hicolor/scalable/apps/$ID.svg" "$PREFIX/share/icons/hicolor/scalable/apps/.$ID.svg.new"
cp "$HERE/bin/datebook" "$PREFIX/bin/.datebook.new"
chmod 755 "$PREFIX/bin/.datebook.new"
mv -f "$PREFIX/share/applications/.$ID.desktop.new" "$PREFIX/share/applications/$ID.desktop"
mv -f "$PREFIX/share/icons/hicolor/scalable/apps/.$ID.svg.new" "$PREFIX/share/icons/hicolor/scalable/apps/$ID.svg"
mv -f "$PREFIX/bin/.datebook.new" "$PREFIX/bin/datebook"
echo "Datebook is installed in $PREFIX ($(cat "$HERE/BUILT-FOR" 2> /dev/null || echo 'Olo release unknown'))."
if [ -n "$OLD" ]; then
    echo "A Datebook window that is open is still the old version. Quit Datebook and start it again."
fi
echo "Start it from Deskbar's Olo menu, under Other Applications, or run datebook in Terminal."
echo "Its reminder service starts with it, and again at each login."
