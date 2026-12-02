#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
bin=${BIN:-target/release/battery-control}
arch=${ARCH:-$(dpkg --print-architecture)}
version=${VERSION:-$(cargo metadata --no-deps --format-version 1 | jq -r '.packages[] | select(.name == "battery-control-ui") | .version')}
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
install -Dm755 "$bin" "$root/usr/bin/battery-control"
install -Dm644 packaging/linux/60-battery-control.rules "$root/usr/lib/udev/rules.d/60-battery-control.rules"
install -Dm644 LICENSE "$root/usr/share/doc/battery-control/copyright"
mkdir -p "$root/DEBIAN"
cat > "$root/DEBIAN/control" <<EOF
Package: battery-control
Version: $version
Architecture: $arch
Maintainer: v0l
Description: Monitor and control batteries, BMSes and power stations
EOF
mkdir -p dist
dpkg-deb --build --root-owner-group "$root" "dist/battery-control_${version}_${arch}.deb"
