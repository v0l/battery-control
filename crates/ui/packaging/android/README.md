# Android

The same egui app as the desktop window, built as a `cdylib` (`battery_control_ui`) and started by a small Kotlin `NativeActivity`. It renders with glow (OpenGL ES).

| Path | What |
|---|---|
| `build.sh` | The only Android build: cargo-ndk, kotlinc, d8, aapt2, zipalign, apksigner, bundletool |
| `AndroidManifest.xml` | Package `com.nostrlabs.batterycontrol`, permissions, USB attach filter |
| `src/com/nostrlabs/batterycontrol/MainActivity.kt` | Permissions, Bluetooth state, window insets, USB listing and the permission prompt |
| `src/com/nostrlabs/batterycontrol/Usb.kt` | USB host transfers for the Rust serial drivers |
| `res/` | Launcher icons (made by `icons.sh` from `icon.svg` and `icon-foreground.svg`) and the USB device filter |
| `play/` | Store listing text, data safety answers, privacy policy, graphics and screenshots |

## How the radios work

- Bluetooth LE goes through btleplug's Android backend. `build.sh` compiles btleplug's own Java classes into the dex, and `JNI_OnLoad` in `crates/ui/src/android.rs` initialises it, so every BLE backend runs unchanged.
- USB serial uses the Android USB host API. `crates/ui/src/usb.rs` drives CDC ACM, FTDI, CH340 and CP210x adapters, and `crates/ui/src/pty.rs` puts each adapter behind a pseudo terminal, so the serial and RS485 backends open it with `tokio-serial` like any `/dev/tty` port. The baud rate they set on the pty is passed on to the chip.
- Settings (`settings.txt`) and pairings (`credentials.json`) live in the app's files folder.

## Build

Needs the Android SDK with `platforms;android-36`, build tools, NDK 28, `cargo-ndk`, a JDK 17 or newer and `jq`. kotlinc and bundletool are fetched into `~/.cache/battery-control-android` on first use.

```sh
crates/ui/packaging/android/build.sh                       # debug arm64 APK, debug key
ABI=x86_64 crates/ui/packaging/android/build.sh            # debug APK for the emulator
RELEASE=1 KEYSTORE=~/nostrlabs-upload.p12 KEYSTORE_PASS=... KEY_ALIAS=upload \
    crates/ui/packaging/android/build.sh                   # signed release APK and AAB
RELEASE=1 crates/ui/packaging/android/build.sh             # unsigned release APK and AAB
```

Output goes to `target/android/`: `battery-control.apk` and, for a release, `battery-control.aab` (or the `-unsigned` names without a keystore). `versionName` is the `battery-control-ui` crate version and `versionCode` is `major*10000 + minor*100 + patch`; set `VERSION_CODE` to override it.

## Try it on the emulator

```sh
emulator -avd <x86_64 avd> -no-window -no-audio -gpu swiftshader_indirect &
ABI=x86_64 crates/ui/packaging/android/build.sh
adb install -r target/android/battery-control.apk
adb shell am start -n com.nostrlabs.batterycontrol/.MainActivity --es mode demo
```

`--es mode demo` shows the demo devices; `demo:pack` or `demo:station` also opens one. `play/capture.sh` takes the store screenshots this way.

## Release signing

A `v*` tag runs the `android` job in `.github/workflows/release.yml`. It signs the arm64 APK and the AAB with the shared Nostr Labs key when these repository secrets are set:

| Secret | Value |
|---|---|
| `SIGNING_KEYSTORE_BASE64` | `base64 -w0` of the keystore (`~/nostrlabs-upload.p12`) |
| `SIGNING_STORE_PASSWORD` | Keystore password |
| `SIGNING_KEY_PASSWORD` | Key password (the same as the store password for this key) |
| `SIGNING_KEY_ALIAS` | `upload` |

Without them the job builds unsigned artifacts, attaches them with `-unsigned` in the name and leaves a warning in the run; it does not fail. The app is not in Play yet, so its first upload sets the Nostr Labs key as the Play upload key.
