# Google Play listing

Everything the Play Console asks for, ready to paste. The Play Console record itself is not created yet; that needs the owner's account (see the play-store-publishing skill).

## App details

| Field | Value |
|---|---|
| App name (30 max) | Battery Control |
| Package | `com.nostrlabs.batterycontrol` |
| Default language | English (United Kingdom) |
| App or game | App |
| Free or paid | Free |
| Category | Tools |
| Contact email | kieran@harkin.me |
| Website | https://github.com/v0l/battery-control |
| Privacy policy URL | https://github.com/v0l/battery-control/blob/main/crates/ui/packaging/android/play/PRIVACY.md |

## Short description (80 max)

```
See every cell and switch your battery, BMS or power station over Bluetooth.
```

## Full description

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

Supported over a USB serial or RS485 adapter on phones and tablets with USB host:
- JK and JBD BMS
- Daly BMS
- PACE and Seplos rack packs
- Pylontech US2000 and US3000 RS485 console
- Victron VE.Direct

USB adapters with CDC ACM, FTDI, CH340 and CP210x chips work without any driver.

There is no account and no cloud. The app talks only to the device you pick, over Bluetooth or the USB cable, and sends nothing anywhere else. Pairings and settings stay on your phone.

Try it without hardware: tick "show demo devices" for a made up 16 cell pack and a power station.

Battery Control is free software under the GPL 3.0. The source is at github.com/v0l/battery-control.
```

## Graphics

| Asset | File |
|---|---|
| App icon 512x512 | `icon-512.png` |
| Feature graphic 1024x500 | `feature-graphic.png` (from `feature-graphic.svg`, rendered by `../icons.sh`) |
| Phone screenshots 1080x1920 | `screenshots/phone-1-devices.png`, `phone-2-pack.png`, `phone-3-controls.png`, `phone-4-station.png` |
| 10 inch tablet screenshots 1440x2560 | `screenshots/tablet-1-pack.png`, `screenshots/tablet-2-station.png` |

All screenshots are 9:16 and come from the demo devices. Take them again with `./capture.sh` against a running emulator with the app installed.

## Release notes for the first upload

```
First release on Android: Bluetooth LE and USB serial batteries, every cell, switches and settings.
```
