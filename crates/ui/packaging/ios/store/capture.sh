#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
OUT=$PWD/screenshots
mkdir -p "$OUT"
APP=../../../../../target/ios/BatteryControl.app
ID=com.nostrlabs.batterycontrol
PHONE=${PHONE:-iPhone 16 Pro Max}
TABLET=${TABLET:-iPad Pro 13-inch (M4)}
AXE=${AXE:-/opt/homebrew/bin/axe}

udid() {
    xcrun simctl list devices available | grep -F "    $1 (" | head -1 | sed -E 's/.*\(([0-9A-F-]{36})\).*/\1/'
}

prepare() {
    xcrun simctl boot "$1" 2>/dev/null || true
    xcrun simctl bootstatus "$1" -b >/dev/null
    xcrun simctl status_bar "$1" override --time 9:41 --batteryState charged --batteryLevel 100 --wifiBars 3 --cellularBars 4 >/dev/null
    xcrun simctl install "$1" "$APP"
}

launch() {
    xcrun simctl terminate "$1" "$ID" 2>/dev/null || true
    xcrun simctl launch "$1" "$ID" --demo ${2:+--open=$2} >/dev/null
    sleep 10
}

shot() {
    xcrun simctl io "$1" screenshot --type=jpeg "$OUT/$2.jpg" >/dev/null 2>&1
    sips -s format png "$OUT/$2.jpg" --out "$OUT/$2.png" >/dev/null
    rm "$OUT/$2.jpg"
    echo "$OUT/$2.png"
}

swipe_up() {
    "$AXE" touch -x 300 -y 85 --down --up --delay 0.15 --udid "$1" >/dev/null
    sleep 1
    "$AXE" swipe --start-x "$2" --start-y "$3" --end-x "$2" --end-y "$4" --duration 0.6 --udid "$1" >/dev/null
    sleep 3
}

P=$(udid "$PHONE")
prepare "$P"
launch "$P"
shot "$P" iphone-1-devices
launch "$P" demo:pack
shot "$P" iphone-2-pack
swipe_up "$P" 220 800 200
shot "$P" iphone-3-controls
launch "$P" demo:station
shot "$P" iphone-4-station

T=$(udid "$TABLET")
prepare "$T"
launch "$T" demo:pack
shot "$T" ipad-1-pack
launch "$T" demo:station
shot "$T" ipad-2-station
