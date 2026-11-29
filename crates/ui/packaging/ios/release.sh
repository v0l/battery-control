#!/usr/bin/env bash
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../../../.." && pwd)
MAC=${MAC:-mac}
REMOTE=${REMOTE:-git/battery-control}
ssh -o ConnectTimeout=8 "$MAC" true || { echo "ssh $MAC failed: unlock FileVault on the Mac first (see ~/.agents/memory/mac-dev-server.md)" >&2; exit 1; }
rsync -az --delete --exclude target --exclude .git "$ROOT/" "$MAC:$REMOTE/"
ssh "$MAC" "cd $REMOTE && TARGET=aarch64-apple-ios BUILD=${BUILD:-} PROVISION=${PROVISION:-} P12=${P12:-} P12_PASS=${P12_PASS:-} bash crates/ui/packaging/ios/build.sh"
VERSION=$(cd "$ROOT" && cargo pkgid -p battery-control-ui | sed 's/.*[#@]//')
mkdir -p "$ROOT/dist"
OUT="$ROOT/dist/battery-control-v$VERSION-ios.ipa"
scp -q "$MAC:$REMOTE/target/ios/battery-control.ipa" "$OUT"
(cd "$ROOT/dist" && sha256sum "$(basename "$OUT")" > "$(basename "$OUT").sha256")
echo "$OUT"
