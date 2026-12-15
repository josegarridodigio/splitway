#!/bin/bash
# Tests the extension in a GNOME Shell of its own: no window, a private home and
# private buses, and an imaginary network. It never touches the user's session.
#
#   scripts/test-extension.sh [directory for screenshots]
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
shots=${1:-}
uuid=splitway@josegarridodigio.github.io
driver=splitway-driver@josegarridodigio.github.io

cargo build --quiet --manifest-path "$root/Cargo.toml" -p splitway --example demo --bin splitway
debug=$(cargo metadata --manifest-path "$root/Cargo.toml" --format-version 1 --no-deps |
    python3 -I -c 'import json, sys; print(json.load(sys.stdin)["target_directory"])')/debug
demo=$debug/examples/demo

failed=0
for scenario in full fresh prefs; do
    # Short, because the path of a socket has a small limit.
    work=$(mktemp -d /tmp/splitway-XXXXXX)
    mkdir -p "$work/home/.local/share/gnome-shell/extensions" "$work/run" "$work/out"
    chmod 700 "$work/run"
    extensions=$work/home/.local/share/gnome-shell/extensions
    "$root/scripts/build-extension.sh" "$extensions/$uuid"
    mkdir "$extensions/$uuid/tests"
    cp "$root/extension/tests/prefs.js" "$extensions/$uuid/tests/"
    cp -R "$root/extension/tests/driver" "$extensions/$driver"

    # The inner script runs on the private session bus. The system bus is
    # private and empty too, so the shell cannot register itself anywhere.
    status=0
    # shellcheck disable=SC2016 # The inner shell expands it, on purpose.
    env -i PATH="$PATH" LANG="${SPLITWAY_TEST_LANG:-C.UTF-8}" \
        HOME="$work/home" XDG_RUNTIME_DIR="$work/run" XDG_CONFIG_HOME="$work/home/.config" \
        XDG_DATA_HOME="$work/home/.local/share" XDG_CACHE_HOME="$work/home/.cache" \
        XDG_CURRENT_DESKTOP=GNOME GSETTINGS_BACKEND=keyfile GIO_USE_VFS=local \
        SPLITWAY_TEST_OUT="$work/out" SPLITWAY_TEST_SCENARIO="$scenario" \
        SPLITWAY_TEST_PREFS="$extensions/$uuid/tests/prefs.js" SPLITWAY_TEST_PROGRAM="$debug/splitway" \
        DEMO="$demo" UUID="$uuid" DRIVER="$driver" \
        timeout 120 dbus-run-session -- bash -c '
            set -eu
            dbus-daemon --session --nofork --nopidfile --address="unix:path=$XDG_RUNTIME_DIR/system" &
            system=$!
            export DBUS_SYSTEM_BUS_ADDRESS="unix:path=$XDG_RUNTIME_DIR/system"
            gsettings set org.gnome.shell disable-user-extensions false
            gsettings set org.gnome.shell welcome-dialog-last-shown-version 999
            gsettings set org.gnome.shell enabled-extensions "[\"$UUID\", \"$DRIVER\"]"
            arguments=
            [ "$SPLITWAY_TEST_SCENARIO" = fresh ] && arguments=fresh
            "$DEMO" $arguments >"$SPLITWAY_TEST_OUT/demo.log" 2>&1 &
            demo=$!
            (
                # What the driver cannot do from inside: make the VPN drop, stop the daemon.
                while kill -0 $demo 2>/dev/null; do
                    [ -e "$SPLITWAY_TEST_OUT/drop" ] && rm "$SPLITWAY_TEST_OUT/drop" && kill -USR1 $demo
                    [ -e "$SPLITWAY_TEST_OUT/stop" ] && kill $demo
                    sleep 0.2
                done
            ) &
            # Without a graphics card the shell would turn its animations off.
            gnome-shell --headless --wayland --no-x11 --force-animations --virtual-monitor 1280x900 \
                >"$SPLITWAY_TEST_OUT/shell.log" 2>&1 || true
            kill $demo $system 2>/dev/null || true
        ' || status=$?

    result=$(cat "$work/out/result" 2>/dev/null || echo "FAILED: the shell did not finish ($status)")
    # An error in our files fails the test even if the scenario went on.
    problems=$(grep -E "JS ERROR|JS WARNING|Splitway|St-CRITICAL|Clutter-CRITICAL" "$work/out/shell.log" |
        grep -vE "Splitway test driver" || true)
    echo "$scenario: $result"
    if [ "$result" != passed ] || [ -n "$problems" ]; then
        failed=1
        [ -n "$problems" ] && echo "$problems"
        tail -n 15 "$work/out/shell.log"
    fi
    if [ -n "$shots" ]; then
        mkdir -p "$shots"
        cp "$work"/out/*.png "$shots/" 2>/dev/null || true
        cp "$work/out/shell.log" "$shots/$scenario.log" 2>/dev/null || true
    fi
    rm -rf "$work"
done
exit $failed
