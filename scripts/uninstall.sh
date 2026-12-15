#!/bin/sh
# Removes Splitway and gives every VPN its original settings back.
#
#   uninstall.sh            keep the list of destinations, for another time
#   uninstall.sh --purge    remove it too
#   uninstall.sh --force    go on even if the VPNs could not be restored
set -eu

uuid="splitway@josegarridodigio.github.io"
data="${XDG_DATA_HOME:-$HOME/.local/share}"
config="${XDG_CONFIG_HOME:-$HOME/.config}"
state="${XDG_STATE_HOME:-$HOME/.local/state}"
bin="$HOME/.local/bin"

purge=no
force=no
for option in "$@"; do
    case "$option" in
    --purge) purge=yes ;;
    --force) force=yes ;;
    *)
        printf 'usage: uninstall.sh [--purge] [--force]\n' >&2
        exit 2
        ;;
    esac
done

systemctl --user --quiet disable --now splitway.service 2>/dev/null || true

# Before anything is removed: afterwards nobody would know the original settings.
if [ -x "$bin/splitway" ]; then
    if ! "$bin/splitway" cleanup; then
        if [ "$force" = no ]; then
            printf '\nThe VPNs could not be restored. Splitway is stopped, but nothing was removed.\n' >&2
            printf 'Fix the problem and try again, or use --force.\n' >&2
            exit 1
        fi
    fi
fi

gnome-extensions disable "$uuid" 2>/dev/null || true
# GNOME remembers it in its lists, and a new installation would start disabled.
for list in enabled-extensions disabled-extensions; do
    uuids="$(gsettings get org.gnome.shell "$list" 2>/dev/null || true)"
    case "$uuids" in
    *"'$uuid'"*)
        gsettings set org.gnome.shell "$list" "$(printf '%s' "$uuids" |
            sed -e "s/'$uuid', //" -e "s/, '$uuid'//" -e "s/'$uuid'//")"
        ;;
    esac
done
rm -rf "$data/gnome-shell/extensions/$uuid"
rm -f "$config/systemd/user/splitway.service" "$bin/splitway"
systemctl --user daemon-reload 2>/dev/null || true
if [ "$purge" = yes ]; then
    rm -rf "$config/splitway" "$state/splitway"
fi
rm -rf "$data/splitway"
printf 'Splitway is gone.\n'
[ "$purge" = yes ] || printf 'Your destinations are still in %s.\n' "$config/splitway"
