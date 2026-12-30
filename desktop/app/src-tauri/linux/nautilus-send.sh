#!/bin/sh
# written by Homeflight
set -f
# Uninstalled, with this script left behind: it does nothing.
command -v homeflight >/dev/null 2>&1 || exit 0
IFS='
'
# Nautilus names the selection twice, here and in "$@": only one of them is used.
if [ -n "$NAUTILUS_SCRIPT_SELECTED_FILE_PATHS" ]; then
    exec homeflight send $NAUTILUS_SCRIPT_SELECTED_FILE_PATHS
fi
exec homeflight send "$@"
