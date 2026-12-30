#!/bin/sh
# written by Homeflight
set -f
# Uninstalled, with this script left behind: it does nothing.
command -v homeflight >/dev/null 2>&1 || exit 0
# Nautilus names the selection twice, here and in a variable. The variable has a name in each line, and a line
# break in a folder's name would make two of one: another file. So it is only used when nothing is given here.
if [ $# -eq 0 ]; then
    # There a line break is %0A, and what has one is not sent.
    case "$NAUTILUS_SCRIPT_SELECTED_URIS" in *%0[Aa]*) exit 1 ;; esac
    IFS='
'
    exec homeflight send $NAUTILUS_SCRIPT_SELECTED_FILE_PATHS
fi
# From the root, so that no name is taken for an option.
for file do
    shift
    case "$file" in /*) ;; *) file="$PWD/$file" ;; esac
    set -- "$@" "$file"
done
exec homeflight send "$@"
