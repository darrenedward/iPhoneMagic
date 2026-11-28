#!/bin/sh

# Best-effort convenience shortcut. The system-wide .desktop entry is always
# installed by the Debian bundle; this only adds a copy for the user who
# initiated a graphical or sudo installation. Never make package installation
# fail because a desktop environment does not expose a Desktop directory.

set -u

desktop_user="${SUDO_USER:-}"
if [ -z "$desktop_user" ] || [ "$desktop_user" = "root" ]; then
    desktop_user=""
    if [ -n "${PKEXEC_UID:-}" ]; then
        desktop_user="$(getent passwd "$PKEXEC_UID" 2>/dev/null | cut -d: -f1)"
    fi
fi

[ -n "$desktop_user" ] || exit 0

entry=/usr/share/applications/iPhoneMagic.desktop
[ -f "$entry" ] || exit 0

user_record="$(getent passwd "$desktop_user" 2>/dev/null || true)"
user_home="$(printf '%s' "$user_record" | cut -d: -f6)"
[ -n "$user_home" ] || exit 0

desktop_dir="$(runuser -u "$desktop_user" -- sh -c '
    if command -v xdg-user-dir >/dev/null 2>&1; then
        xdg-user-dir DESKTOP
    else
        printf "%s/Desktop\\n" "$HOME"
    fi
' 2>/dev/null || printf '%s/Desktop\\n' "$user_home")"

[ -d "$desktop_dir" ] || exit 0

shortcut="$desktop_dir/iPhoneMagic.desktop"
[ -e "$shortcut" ] && exit 0

user_uid="$(id -u "$desktop_user" 2>/dev/null || true)"
user_gid="$(id -g "$desktop_user" 2>/dev/null || true)"
[ -n "$user_uid" ] && [ -n "$user_gid" ] || exit 0

install -o "$user_uid" -g "$user_gid" -m 0644 "$entry" "$shortcut" 2>/dev/null || exit 0

# Some desktop environments require an explicit trust bit for launchers.
if command -v gio >/dev/null 2>&1; then
    runuser -u "$desktop_user" -- gio set "$shortcut" metadata::trusted true >/dev/null 2>&1 || true
fi

exit 0
