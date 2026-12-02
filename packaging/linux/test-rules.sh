#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
rules=packaging/linux/60-battery-control.rules
source=crates/ui/src/usb.rs

udevadm verify "$rules"

lower() { tr 'A-F' 'a-f'; }

for vid in $(grep -o 'idVendor}=="[0-9a-f]*"' "$rules" | grep -o '"[0-9a-f]*"' | tr -d '"' | sort -u); do
    grep -qiE "0x$vid if" "$source" || { echo "vendor $vid not in $source" >&2; exit 1; }
done

for pid in $(grep -o 'idProduct}=="[0-9a-f]*"' "$rules" | grep -o '"[0-9a-f]*"' | tr -d '"' | sort -u); do
    grep -E '^const (FTDI|CH340|CP210X)' "$source" | lower | grep -q "0x$pid" || { echo "product $pid not in $source" >&2; exit 1; }
done

for pid in $(grep -E '^const (FTDI|CH340|CP210X)' "$source" | grep -o '0x[0-9A-Fa-f]*' | sed 's/0x//' | lower); do
    grep -q "idProduct}==\"$pid\"" "$rules" || { echo "product $pid from $source missing in rules" >&2; exit 1; }
done

echo ok
