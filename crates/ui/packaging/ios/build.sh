#!/usr/bin/env bash
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../../../.." && pwd)
cd "$ROOT"
[ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"

TARGET=${TARGET:-aarch64-apple-ios-sim}
BUNDLE_ID=${BUNDLE_ID:-com.nostrlabs.batterycontrol}
VERSION=$(cargo pkgid -p battery-control-ui | sed 's/.*[#@]//')
BUILD=${BUILD:-$(date -u +%Y%m%d%H%M)}
OUT=target/ios
APP=$OUT/BatteryControl.app
IPA=$OUT/battery-control.ipa

case "$TARGET" in
    aarch64-apple-ios) platform=iphoneos; plat_name=iPhoneOS ;;
    aarch64-apple-ios-sim) platform=iphonesimulator; plat_name=iPhoneSimulator ;;
    *) echo "TARGET must be aarch64-apple-ios or aarch64-apple-ios-sim" >&2; exit 1 ;;
esac

find_profile() {
    local dir f id wildcard=""
    for dir in "$HOME/Library/MobileDevice/Provisioning Profiles" "$HOME/Library/Developer/Xcode/UserData/Provisioning Profiles"; do
        for f in "$dir"/*.mobileprovision; do
            [ -f "$f" ] || continue
            id=$(security cms -D -i "$f" 2>/dev/null | plutil -extract Entitlements.application-identifier raw -o - - 2>/dev/null || true)
            case "$id" in
                *."$BUNDLE_ID") echo "$f"; return ;;
                *.\*) wildcard=$f ;;
            esac
        done
    done
    if [ -n "$wildcard" ]; then
        echo "no profile for $BUNDLE_ID, using the wildcard development profile: the ipa runs on registered devices only and cannot go to the App Store" >&2
        echo "$wildcard"
    fi
}

if [ "$platform" = iphoneos ]; then
    PROVISION=${PROVISION:-$(find_profile)}
    if [ -z "$PROVISION" ]; then
        echo "no provisioning profile for $BUNDLE_ID: make an App Store profile in the developer portal and set PROVISION" >&2
        exit 1
    fi
fi

IPHONEOS_DEPLOYMENT_TARGET=15.0 cargo build --locked -p battery-control-ui --bin battery-control --release --target "$TARGET"

rm -rf "$APP" "$IPA" "$OUT/Assets.xcassets" "$OUT/ipa"
mkdir -p "$APP"
cp "target/$TARGET/release/battery-control" "$APP/battery-control"
sed -e "s/__BUNDLE_ID__/$BUNDLE_ID/" -e "s/__VERSION__/$VERSION/" -e "s/__BUILD__/$BUILD/" \
    -e "s/__PLATFORM__/$plat_name/" "$HERE/Info.plist" > "$APP/Info.plist"
echo "APPL????" > "$APP/PkgInfo"

icons=$OUT/Assets.xcassets/AppIcon.appiconset
mkdir -p "$icons"
images=""
for spec in iphone:20:2 iphone:20:3 iphone:29:2 iphone:29:3 iphone:40:2 iphone:40:3 iphone:60:2 iphone:60:3 \
            ipad:20:1 ipad:20:2 ipad:29:1 ipad:29:2 ipad:40:1 ipad:40:2 ipad:76:1 ipad:76:2 ipad:83.5:2; do
    IFS=: read -r idiom size scale <<<"$spec"
    px=$(awk "BEGIN{printf \"%d\", $size*$scale + 0.5}")
    name="icon-$idiom-$size@${scale}x.png"
    sips -z "$px" "$px" "$HERE/icon-1024.png" --out "$icons/$name" >/dev/null
    images="$images{\"filename\":\"$name\",\"idiom\":\"$idiom\",\"scale\":\"${scale}x\",\"size\":\"${size}x${size}\"},"
done
cp "$HERE/icon-1024.png" "$icons/icon-marketing.png"
echo "{\"images\":[$images{\"filename\":\"icon-marketing.png\",\"idiom\":\"ios-marketing\",\"scale\":\"1x\",\"size\":\"1024x1024\"}],\"info\":{\"author\":\"xcode\",\"version\":1}}" > "$icons/Contents.json"
echo '{"info":{"author":"xcode","version":1}}' > "$OUT/Assets.xcassets/Contents.json"
xcrun actool "$OUT/Assets.xcassets" --compile "$APP" --platform "$platform" --minimum-deployment-target 15.0 \
    --app-icon AppIcon --output-partial-info-plist "$OUT/icons.plist" --target-device iphone --target-device ipad >/dev/null
/usr/libexec/PlistBuddy -c "Merge $OUT/icons.plist" "$APP/Info.plist" >/dev/null

if [ "$platform" = iphonesimulator ]; then
    codesign --force --sign - "$APP"
    echo "$APP"
    exit 0
fi

sdk_build=$(xcrun --sdk iphoneos --show-sdk-build-version)
sdk_ver=$(xcrun --sdk iphoneos --show-sdk-version)
xc_ver=$(/usr/libexec/PlistBuddy -c "Print :DTXcode" /Applications/Xcode.app/Contents/Info.plist)
xc_build=$(/usr/libexec/PlistBuddy -c "Print :ProductBuildVersion" /Applications/Xcode.app/Contents/version.plist)
for kv in "DTPlatformName:iphoneos" "DTSDKName:iphoneos$sdk_ver" "DTSDKBuild:$sdk_build" "DTPlatformVersion:$sdk_ver" \
          "DTPlatformBuild:$sdk_build" "DTXcode:$xc_ver" "DTXcodeBuild:$xc_build" \
          "DTCompiler:com.apple.compilers.llvm.clang.1_0" "BuildMachineOSBuild:$(sw_vers -buildVersion)"; do
    /usr/libexec/PlistBuddy -c "Add :${kv%%:*} string ${kv#*:}" "$APP/Info.plist"
done

cp "$PROVISION" "$APP/embedded.mobileprovision"
security cms -D -i "$PROVISION" > "$OUT/profile.plist"
plutil -extract Entitlements xml1 -o "$OUT/entitlements.plist" "$OUT/profile.plist"
team=$(plutil -extract TeamIdentifier.0 raw -o - "$OUT/profile.plist")
plutil -replace application-identifier -string "$team.$BUNDLE_ID" "$OUT/entitlements.plist"

if [ -z "${SIGN_IDENTITY:-}" ]; then
    if plutil -extract ProvisionsAllDevices raw -o - "$OUT/profile.plist" >/dev/null 2>&1 \
        || ! plutil -extract ProvisionedDevices raw -o - "$OUT/profile.plist" >/dev/null 2>&1; then
        SIGN_IDENTITY="Apple Distribution"
    else
        SIGN_IDENTITY="Apple Development"
    fi
fi

if [ -n "${P12:-}" ]; then
    KEYCHAIN=${KEYCHAIN:-$HOME/Library/Keychains/battery-control.keychain-db}
    KC_PW=battery-control-build
    security delete-keychain "$KEYCHAIN" 2>/dev/null || true
    security create-keychain -p "$KC_PW" "$KEYCHAIN"
    security set-keychain-settings -t 3600 "$KEYCHAIN"
    security unlock-keychain -p "$KC_PW" "$KEYCHAIN"
    security import "$P12" -k "$KEYCHAIN" -P "${P12_PASS:?set P12_PASS for $P12}" -T /usr/bin/codesign >/dev/null
    security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$KC_PW" "$KEYCHAIN" >/dev/null
    security list-keychains -d user -s "$KEYCHAIN" $(security list-keychains -d user | tr -d '"')
fi

codesign --force --timestamp --sign "$SIGN_IDENTITY" ${KEYCHAIN:+--keychain "$KEYCHAIN"} \
    --entitlements "$OUT/entitlements.plist" "$APP"
codesign --verify --deep --strict "$APP"

mkdir -p "$OUT/ipa/Payload"
cp -R "$APP" "$OUT/ipa/Payload/"
(cd "$OUT/ipa" && /usr/bin/zip -qry ../battery-control.ipa Payload)
rm -rf "$OUT/ipa"
echo "$IPA"
