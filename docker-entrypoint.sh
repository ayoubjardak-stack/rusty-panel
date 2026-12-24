#!/bin/sh
# Runs Rusty Panel and its Minecraft servers as the "rusty" user, not root.
# Files in /data made by older versions (as root) are handed to rusty once.
# If that can't be done (for example a Windows or network folder that doesn't
# keep owners), the panel keeps running as root, as before.
# Set RUSTY_RUN_AS_ROOT=yes to always run as root.

if [ "$(id -u)" != "0" ] || [ "${RUSTY_RUN_AS_ROOT:-no}" = "yes" ]; then
    exec /usr/local/bin/rusty-panel "$@"
fi

mkdir -p /data 2>/dev/null
if [ -n "$(find /data -xdev ! -user rusty -print -quit 2>/dev/null)" ]; then
    echo "Rusty Panel: giving the files in /data to the rusty user (only needed once, can take a minute)..."
    find /data -xdev ! -user rusty -exec chown -h rusty:rusty {} + 2>/dev/null
fi

# Only switch user if rusty can really write there.
probe="/data/.rusty-write-test-$$"
if setpriv --reuid=rusty --regid=rusty --init-groups sh -c "touch '$probe' && rm -f '$probe'" 2>/dev/null \
   && [ -z "$(find /data -xdev ! -user rusty -print -quit 2>/dev/null)" ]; then
    exec setpriv --reuid=rusty --regid=rusty --init-groups /usr/local/bin/rusty-panel "$@"
fi
rm -f "$probe" 2>/dev/null
echo "Rusty Panel: the files in /data can't be given to the rusty user here, so it runs as root like before."
exec /usr/local/bin/rusty-panel "$@"
