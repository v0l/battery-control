#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
HERE=$PWD
CHROME=${CHROME:-$(command -v google-chrome || command -v chromium || command -v chromium-browser)}
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT

render() {
    local svg=$1 size=$2 out=$3
    printf '<html><body style="margin:0;background:transparent"><img src="file://%s" style="width:%spx;height:%spx;display:block"></body></html>' \
        "$HERE/$svg" "$size" "$size" > "$T/page.html"
    "$CHROME" --headless=new --disable-gpu --hide-scrollbars --default-background-color=00000000 \
        --window-size="$size,$size" --screenshot="$T/shot.png" "file://$T/page.html" >/dev/null 2>&1
    mkdir -p "$(dirname "$out")"
    mv "$T/shot.png" "$out"
}

for pair in mdpi:1 hdpi:1.5 xhdpi:2 xxhdpi:3 xxxhdpi:4; do
    d=${pair%%:*}
    m=${pair##*:}
    render icon.svg "$(awk "BEGIN{print int(48*$m)}")" "res/mipmap-$d/ic_launcher.png"
    render icon-foreground.svg "$(awk "BEGIN{print int(108*$m)}")" "res/mipmap-$d/ic_launcher_foreground.png"
done
render icon.svg 512 play/icon-512.png
render_wide() {
    printf '<html><body style="margin:0"><img src="file://%s" style="width:1024px;height:500px;display:block"></body></html>' \
        "$HERE/$1" > "$T/page.html"
    "$CHROME" --headless=new --disable-gpu --hide-scrollbars --window-size=1024,500 \
        --screenshot="$T/shot.png" "file://$T/page.html" >/dev/null 2>&1
    mv "$T/shot.png" "$2"
}
render_wide play/feature-graphic.svg play/feature-graphic.png
echo "icons written under $HERE/res and $HERE/play"
