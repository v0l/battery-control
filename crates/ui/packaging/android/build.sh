#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../../../.."
ROOT=$PWD
PKG=crates/ui/packaging/android
SDK=${ANDROID_HOME:-$HOME/Android/Sdk}
export ANDROID_HOME=$SDK
export ANDROID_NDK_ROOT=${ANDROID_NDK_ROOT:-${ANDROID_NDK_HOME:-$(ls -d "$SDK"/ndk/* | sort -V | tail -1)}}
export ANDROID_NDK_HOME=$ANDROID_NDK_ROOT
BT=$(ls -d "$SDK"/build-tools/* | sort -V | tail -1)
TARGET_SDK=36
JAR=$SDK/platforms/android-$TARGET_SDK/android.jar
[ -f "$JAR" ] || { echo "no $JAR; install it with sdkmanager \"platforms;android-$TARGET_SDK\"" >&2; exit 1; }
CACHE=${ANDROID_TOOLS_CACHE:-$HOME/.cache/battery-control-android}
KOTLIN_VERSION=2.4.21
KOTLIN_HOME=${KOTLIN_HOME:-$CACHE/kotlinc}
BUNDLETOOL_VERSION=1.18.1
BUNDLETOOL=${BUNDLETOOL:-$CACHE/bundletool-$BUNDLETOOL_VERSION.jar}
OUT=$ROOT/target/android
LIBNAME=libbattery_control_ui.so

ABI=${ABI:-arm64-v8a}
case "$ABI" in arm64-v8a|x86_64) ;; *) echo "ABI must be arm64-v8a or x86_64" >&2; exit 1 ;; esac
if [ -n "${RELEASE:-}" ]; then FLAG=--release; DEBUGGABLE=false; else FLAG=; DEBUGGABLE=true; fi

mkdir -p "$CACHE"
if [ ! -x "$KOTLIN_HOME/bin/kotlinc" ]; then
    echo "fetching kotlinc $KOTLIN_VERSION"
    curl -fsSL -o "$CACHE/kotlinc.zip" \
        "https://github.com/JetBrains/kotlin/releases/download/v$KOTLIN_VERSION/kotlin-compiler-$KOTLIN_VERSION.zip"
    unzip -q -o "$CACHE/kotlinc.zip" -d "$(dirname "$KOTLIN_HOME")"
fi
if [ -n "${RELEASE:-}" ] && [ ! -f "$BUNDLETOOL" ]; then
    echo "fetching bundletool $BUNDLETOOL_VERSION"
    curl -fsSL -o "$BUNDLETOOL" \
        "https://github.com/google/bundletool/releases/download/$BUNDLETOOL_VERSION/bundletool-all-$BUNDLETOOL_VERSION.jar"
fi

echo "== rust"
JNI=$ROOT/target/android-jni
rm -rf "$JNI"
cargo ndk --platform 26 -t "$ABI" -o "$JNI" build -p battery-control-ui --lib --locked $FLAG
LIB=$JNI/$ABI/$LIBNAME
[ -f "$LIB" ] || { echo "cargo ndk did not produce $LIB" >&2; exit 1; }
if [ -n "${RELEASE:-}" ]; then
    STRIP=$(find "$ANDROID_NDK_ROOT"/toolchains/llvm/prebuilt -name llvm-strip | head -1)
    "$STRIP" --strip-unneeded "$LIB"
fi

rm -rf "$OUT"; mkdir -p "$OUT/dex" "$OUT/stage/lib/$ABI"

echo "== kotlin"
"$KOTLIN_HOME/bin/kotlinc" -nowarn -jvm-target 17 -cp "$JAR" -d "$OUT/app.jar" "$PKG"/src/com/nostrlabs/batterycontrol/*.kt
BTLE=$(cargo metadata --format-version 1 --locked | jq -r '.packages[] | select(.name == "btleplug") | .manifest_path' | xargs dirname)
mkdir -p "$OUT/btleplug"
mapfile -t JAVA_SRC < <(find "$BTLE/src/droidplug/java/src/main/java" -name '*.java')
javac -nowarn -Xlint:none -source 17 -target 17 -cp "$JAR" -d "$OUT/btleplug" "${JAVA_SRC[@]}"
(cd "$OUT/btleplug" && jar cf "$OUT/btleplug.jar" .)
"$BT/d8" --release --min-api 26 --lib "$JAR" --output "$OUT/dex" \
    "$OUT/app.jar" "$OUT/btleplug.jar" "$KOTLIN_HOME/lib/kotlin-stdlib.jar"

echo "== manifest and resources"
VERSION=$(cargo pkgid -p battery-control-ui | sed 's/.*[#@]//')
IFS=. read -r MAJOR MINOR PATCH <<<"${VERSION%%[-+]*}"
CODE=${VERSION_CODE:-$((MAJOR * 10000 + MINOR * 100 + PATCH))}
sed "s/@DEBUGGABLE@/$DEBUGGABLE/" "$PKG/AndroidManifest.xml" > "$OUT/AndroidManifest.xml"
"$BT/aapt2" compile --dir "$PKG/res" -o "$OUT/res.zip"
LINK=(-I "$JAR" --manifest "$OUT/AndroidManifest.xml" --min-sdk-version 26 --target-sdk-version "$TARGET_SDK"
    --version-code "$CODE" --version-name "$VERSION" "$OUT/res.zip")
"$BT/aapt2" link -o "$OUT/base.apk" "${LINK[@]}"
cp "$LIB" "$OUT/stage/lib/$ABI/"
cp "$OUT/dex/classes.dex" "$OUT/stage/classes.dex"
(cd "$OUT/stage" && zip -q -9 "$OUT/base.apk" classes.dex && zip -q -0 "$OUT/base.apk" "lib/$ABI/$LIBNAME")
"$BT/zipalign" -f -p 4 "$OUT/base.apk" "$OUT/aligned.apk"

APK=$OUT/battery-control.apk
AAB=$OUT/battery-control.aab
if [ -n "${KEYSTORE:-}" ]; then
    "$BT/apksigner" sign --ks "$KEYSTORE" --ks-pass "pass:${KEYSTORE_PASS:?KEYSTORE_PASS is needed with KEYSTORE}" \
        --key-pass "pass:${KEY_PASS:-$KEYSTORE_PASS}" ${KEY_ALIAS:+--ks-key-alias "$KEY_ALIAS"} \
        --out "$APK" "$OUT/aligned.apk"
elif [ -n "${RELEASE:-}" ]; then
    APK=$OUT/battery-control-unsigned.apk
    cp "$OUT/aligned.apk" "$APK"
    echo "no KEYSTORE: $APK is NOT signed"
else
    "$BT/apksigner" sign --ks "$HOME/.android/debug.keystore" --ks-pass pass:android \
        --key-pass pass:android --out "$APK" "$OUT/aligned.apk"
fi
rm -f "$APK.idsig"

if [ -n "${RELEASE:-}" ]; then
    echo "== bundle"
    "$BT/aapt2" link --proto-format -o "$OUT/proto.apk" "${LINK[@]}"
    rm -rf "$OUT/module" && mkdir -p "$OUT/module/manifest" "$OUT/module/dex" "$OUT/module/lib/$ABI"
    (cd "$OUT/module" && unzip -q "$OUT/proto.apk" && mv AndroidManifest.xml manifest/)
    cp "$OUT/dex/classes.dex" "$OUT/module/dex/"
    cp "$LIB" "$OUT/module/lib/$ABI/"
    (cd "$OUT/module" && zip -q -r "$OUT/base-module.zip" .)
    rm -f "$OUT/unsigned.aab"
    java -jar "$BUNDLETOOL" build-bundle --modules="$OUT/base-module.zip" --output="$OUT/unsigned.aab"
    java -jar "$BUNDLETOOL" validate --bundle="$OUT/unsigned.aab" >/dev/null
    if [ -n "${KEYSTORE:-}" ]; then
        cp "$OUT/unsigned.aab" "$AAB"
        jarsigner -sigalg SHA256withRSA -digestalg SHA-256 -keystore "$KEYSTORE" \
            -storepass "$KEYSTORE_PASS" -keypass "${KEY_PASS:-$KEYSTORE_PASS}" "$AAB" "${KEY_ALIAS:?KEY_ALIAS is needed to sign the bundle}" >/dev/null
        rm "$OUT/unsigned.aab"
    else
        AAB=$OUT/battery-control-unsigned.aab
        mv "$OUT/unsigned.aab" "$AAB"
        echo "no KEYSTORE: $AAB is NOT signed"
    fi
fi

echo "== check"
LISTING=$(unzip -l "$APK")
grep -q "lib/$ABI/$LIBNAME" <<<"$LISTING" || { echo "APK has no native library" >&2; exit 1; }
[ "$(grep -c ' lib/' <<<"$LISTING")" = 1 ] || { echo "APK has libraries for other ABIs" >&2; exit 1; }
unzip -p "$APK" classes.dex > "$OUT/check.dex"
for cls in com/nostrlabs/batterycontrol/MainActivity com/nostrlabs/batterycontrol/Usb \
    com/nonpolynomial/btleplug/android/impl/Adapter io/github/gedgygedgy/rust/future/Future; do
    grep -aq "L$cls;" "$OUT/check.dex" || { echo "APK has no $cls in classes.dex" >&2; exit 1; }
done
rm -f "$OUT/check.dex"
BADGING=$("$BT/aapt2" dump badging "$APK")
grep -q "package: name='com.nostrlabs.batterycontrol' versionCode='$CODE' versionName='$VERSION'" <<<"$BADGING" \
    || { echo "APK badging is wrong: $(head -1 <<<"$BADGING")" >&2; exit 1; }
if [ -n "${RELEASE:-}" ]; then
    ! grep -q application-debuggable <<<"$BADGING" || { echo "release APK is debuggable" >&2; exit 1; }
fi
echo "built $APK (version $VERSION, code $CODE)"
[ -n "${RELEASE:-}" ] && echo "built $AAB"
exit 0
