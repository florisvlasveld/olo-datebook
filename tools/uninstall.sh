#!/bin/sh
# Takes away what install.sh put in PREFIX (~/.local unless given), and
# the login item that starts the reminder service. Close Datebook first.
#
#   ./uninstall.sh [PREFIX]
#
# Your calendars stay at Google, and your accounts in Olo's Integrations.
# The copy on this computer stays too, in ~/.local/share/datebook, because
# it may hold changes Google never got.
set -eu
PREFIX=${1:-$HOME/.local}
case $PREFIX in /*) ;; *) PREFIX=$(pwd)/$PREFIX ;; esac
ID=io.github.florisvlasveld.Datebook
rm -f "$PREFIX/bin/datebook" \
    "$PREFIX/share/applications/$ID.desktop" \
    "$PREFIX/share/icons/hicolor/scalable/apps/$ID.svg"
# (A Datebook somewhere else keeps its login item.)
ITEM="${XDG_CONFIG_HOME:-$HOME/.config}/autostart/$ID.Service.desktop"
if grep -qF "\"$PREFIX/bin/datebook\"" "$ITEM" 2> /dev/null; then rm -f "$ITEM"; fi
echo "Datebook is removed from $PREFIX."
if [ -d "${XDG_DATA_HOME:-$HOME/.local/share}/datebook" ]; then
    echo "Its copy of your calendars is still in ${XDG_DATA_HOME:-$HOME/.local/share}/datebook. Delete that folder if you no longer need it."
fi
echo "The reminder service ends by itself."
