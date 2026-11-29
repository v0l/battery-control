# App Store listing

Everything App Store Connect asks for, ready to paste. The App Store Connect record is not created yet and nothing is uploaded; that needs the owner's go ahead (see the app-store-publishing skill).

## App record

| Field | Value |
|---|---|
| Platform | iOS (iPhone and iPad) |
| Name (30 max) | Battery Control |
| Primary language | English (U.K.) |
| Bundle ID | `com.nostrlabs.batterycontrol` (register it in Certificates, Identifiers and Profiles first, no capabilities) |
| SKU | `batterycontrol` |
| User access | Full access |

## App Information

| Field | Value |
|---|---|
| Subtitle (30 max) | Every cell of your battery |
| Category | Utilities |
| Secondary category | Productivity |
| Content rights | No third party content |
| Age rating | 4+ (answer None or No to every question) |
| Privacy policy URL | https://github.com/v0l/battery-control/blob/main/crates/ui/packaging/ios/store/PRIVACY.md |

## Pricing and availability

Free, all countries and regions.

## Version page

### Promotional text (170 max)

```
See what your battery management system sees: charge, every cell, temperatures and alarms, over Bluetooth, with no account and no cloud.
```

### Description

```
Battery Control talks straight to your own battery. Pick it from the list, connect, and you see what the battery management system sees: charge, pack voltage, current, power in and out, the voltage of every cell with the ones being balanced marked, temperatures, alarms and a history plot.

Where the device allows it you can also switch charging and discharging, the balancer and output ports, change settings such as the charge limit, and pair with devices that ask for it.

Supported over Bluetooth LE:
- Anker SOLIX power stations
- JK BMS
- JBD, Xiaoxiang and Overkill Solar BMS
- SOK batteries
- Renogy smart batteries (BT-1 and BT-2)
- Bluetti power stations
- Jackery power stations
- EcoFlow power stations (experimental)

There is no account and no cloud. The app talks only to the device you pick, over Bluetooth, and sends nothing anywhere else. Pairings and settings stay on your phone.

Try it without hardware: tick "show demo devices" for a made up 16 cell pack and a power station.

Battery Control is free software under the GPL 3.0. The source is at github.com/v0l/battery-control.
```

### Keywords (100 max)

```
battery,bms,lifepo4,jk,jbd,bluetti,jackery,ecoflow,anker,renogy,solar,cells,power station,bluetooth
```

### Other fields

| Field | Value |
|---|---|
| Support URL | https://github.com/v0l/battery-control/issues |
| Marketing URL | https://github.com/v0l/battery-control |
| Copyright | 2026 Kieran Harkin |
| Version | the `battery-control-ui` crate version (`CFBundleShortVersionString`) |
| Sign-in required | No |
| Review contact | Kieran Harkin, kieran@harkin.me, phone from the owner |

### Review notes

```
The app talks to batteries and power stations over Bluetooth LE. The reviewer will not have one, so please use the built in demo: on the first screen tick "show demo devices", pick "Demo 16S pack" and press connect. The battery screen shows every cell, and the outputs and settings cards can be changed (try the Charging switch or the charge limit). "Demo power station" shows a power station with output ports.

Bluetooth is used only to find and talk to the battery the user picks. The app has no account, sends no data off the device and uses no network.
```

### What's New (first release)

```
First release on iPhone and iPad.
```

## Screenshots

All are from the demo devices in the iOS simulator, taken by `capture.sh` (run it on the Mac after `../build.sh` has built the simulator app).

| Slot | Size | Files |
|---|---|---|
| iPhone 6.9 inch | 1320x2868 | `screenshots/iphone-1-devices.png`, `iphone-2-pack.png`, `iphone-3-controls.png`, `iphone-4-station.png` |
| iPad 13 inch | 2064x2752 | `screenshots/ipad-1-pack.png`, `screenshots/ipad-2-station.png` |

Smaller iPhone and iPad sizes are scaled from these by App Store Connect.

## App icon

`../icon-1024.png` (1024x1024, no alpha). The build compiles it into the asset catalogue, so App Store Connect takes it from the build.

## Export compliance

`ITSAppUsesNonExemptEncryption` is false in `Info.plist`, so the question is not asked per build. The app has no network. The Anker and EcoFlow backends use AES on the Bluetooth link because those devices require it, which reads as the exemption for authentication and data protection with the user's own equipment. This is the owner's declaration to Apple: confirm it before the first upload, and set the key to true in `../Info.plist` if you decide otherwise.
