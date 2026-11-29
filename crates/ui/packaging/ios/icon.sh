#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
CHROME=${CHROME:-$(command -v google-chrome || command -v chromium || command -v chromium-browser)}
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
printf '<html><body style="margin:0;background:#0B1014"><img src="file://%s" style="width:1024px;height:1024px;display:block"></body></html>' \
    "$PWD/icon.svg" > "$T/page.html"
"$CHROME" --headless=new --disable-gpu --hide-scrollbars --window-size=1024,1024 \
    --screenshot="$T/shot.png" "file://$T/page.html" >/dev/null 2>&1
python3 -c "from PIL import Image; Image.open('$T/shot.png').convert('RGB').save('icon-1024.png')"
echo icon-1024.png
