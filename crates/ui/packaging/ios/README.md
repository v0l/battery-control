# iOS

The same egui app as the desktop window, built as a plain `battery-control` binary for `aarch64-apple-ios` (iPhone and iPad) and `aarch64-apple-ios-sim` (the simulator). It renders with wgpu on Metal and needs no Xcode project.

| Path | What |
|---|---|
| `build.sh` | Builds the `.app` on the Mac: cargo, Info.plist, icons through `actool`, signing, and the `.ipa` for a device build |
| `release.sh` | From the desktop: rsyncs to `ssh mac`, runs `build.sh` for a device, and copies `dist/battery-control-v<version>-ios.ipa` and its SHA-256 back |
| `Info.plist` | Bundle `com.nostrlabs.batterycontrol`, Bluetooth usage text, `ITSAppUsesNonExemptEncryption` false, iPhone and iPad |
| `icon.svg`, `icon.sh`, `icon-1024.png` | The square App Store icon (no alpha, iOS rounds the corners) |
| `store/` | App Store listing text, App Privacy answers, privacy policy, screenshots and `capture.sh` |

## How the platform works

- Bluetooth LE goes through btleplug's CoreBluetooth backend, so every BLE backend runs unchanged. `crates/ui/src/ios.rs` keeps a `CBCentralManager` to read the Bluetooth state and the permission, and the device list shows a card when Bluetooth is off, refused or missing.
- Serial and RS485 backends are left out of the iOS build (`crates/ui/Cargo.toml` turns on only the BLE features there), and the serial checkbox is hidden.
- Settings (`settings.txt`) and pairings (`credentials.json`) live in the app's `Library/Application Support/battery_control`.
- `vendor/` at the repo root holds eframe, egui-wgpu and egui-winit 0.37.0 with two iOS fixes, patched in through `[patch.crates-io]`: the wgpu surface is sized to the whole screen like the egui layout (upstream egui cd5caec, not released yet; without it taps land below what is drawn), and the Return key of the soft keyboard reaches egui as Enter, so settings can be submitted. Drop the patches once an egui release carries both.

## Build

On the Mac (`ssh mac`, see `~/.agents/memory/mac-dev-server.md`):

```sh
crates/ui/packaging/ios/build.sh                                   # simulator app, target/ios/BatteryControl.app
TARGET=aarch64-apple-ios crates/ui/packaging/ios/build.sh          # signed device app and target/ios/battery-control.ipa
```

A device build needs an App Store provisioning profile whose App ID is `com.nostrlabs.batterycontrol`. `build.sh` looks for it in the usual profile folders and in `~/kgdist`, or takes `PROVISION=path`. It signs with the `Apple Distribution` identity; set `P12=~/kgdist/dist.p12 P12_PASS=...` to sign from a throwaway keychain, which is needed when signing from a non-interactive ssh session. `BUILD` sets `CFBundleVersion` (default: the UTC time, so it always rises); `CFBundleShortVersionString` is the crate version.

From the desktop: `crates/ui/packaging/ios/release.sh` (the same variables pass through).

## Try it in the simulator

```sh
xcrun simctl install booted target/ios/BatteryControl.app
xcrun simctl launch booted com.nostrlabs.batterycontrol --demo --open=demo:pack
```

`--demo` shows the demo devices and `--open=demo:pack` or `--open=demo:station` also opens one. `store/capture.sh` takes the store screenshots this way.

## Before the first upload

1. Register the bundle ID `com.nostrlabs.batterycontrol` in the developer portal and make an App Store provisioning profile for it with the existing Apple Distribution certificate; put it in `~/kgdist/batterycontrol.mobileprovision` on the Mac.
2. Create the App Store Connect record and fill it from `store/LISTING.md` and `store/PRIVACY_ANSWERS.md`.
3. `release.sh`, then `xcrun altool --validate-app` and `--upload-app` as in the app-store-publishing skill.
