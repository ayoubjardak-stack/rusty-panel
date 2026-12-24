#!/bin/sh
# Runs Rusty Panel and its Minecraft servers as the "rusty" user, not root.
# Files in /data made by older versions (as root) are handed to rusty once.
# Set RUSTY_RUN_AS_ROOT=yes to keep running as root.
set -e
if [ "$(id -u)" = "0" ] && [ "${RUSTY_RUN_AS_ROOT:-no}" != "yes" ]; then
    mkdir -p /data
    if [ -n "$(find /data -xdev ! -user rusty -print -quit 2>/dev/null)" ]; then
        echo "Rusty Panel: giving the files in /data to the rusty user (only needed once)..."
        chown -R rusty:rusty /data
    fi
    exec setpriv --reuid=rusty --regid=rusty --init-groups /usr/local/bin/rusty-panel "$@"
fi
exec /usr/local/bin/rusty-panel "$@"
