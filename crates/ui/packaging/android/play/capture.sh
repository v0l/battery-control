#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
SERIAL=${SERIAL:-$(adb devices | awk '/emulator-/{print $1; exit}')}
[ -n "$SERIAL" ] || { echo "start an emulator first (see crates/ui/packaging/android/README.md)" >&2; exit 1; }
A="adb -s $SERIAL"
PKG=com.nostrlabs.batterycontrol
mkdir -p screenshots

launch() {
    $A shell am force-stop $PKG
    $A shell am start -n $PKG/.MainActivity --es mode "$1" >/dev/null
    sleep 9
}

shot() {
    $A exec-out screencap -p > "screenshots/$1.png"
    echo "screenshots/$1.png"
}

$A shell pm grant $PKG android.permission.BLUETOOTH_SCAN || true
$A shell pm grant $PKG android.permission.BLUETOOTH_CONNECT || true

$A shell wm size 1080x1920
$A shell wm density 420
launch demo
shot phone-1-devices
launch demo:pack
shot phone-2-pack
$A shell input swipe 540 1700 540 500 400
sleep 2
shot phone-3-controls
launch demo:station
shot phone-4-station

$A shell wm size 1440x2560
$A shell wm density 300
launch demo:pack
shot tablet-1-pack
launch demo:station
shot tablet-2-station

$A shell wm size reset
$A shell wm density reset
