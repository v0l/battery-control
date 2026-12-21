# Changelog

All notable changes to battery control are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and versions follow
[Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.3.0] - 2026-12-21

This release is 0.3.0 and not 0.2.2 because the library changed in ways callers can see: `Error` has a new variant, `NotConfirmed`, and a control write now returns an error where it used to return Ok when the device did not confirm it. `DalyBattery` is also no longer `Sync`. `cargo semver-checks` against v0.2.1 reports that a new major version is required (2 major and 0 minor checks failed).

### Added
- Every control write (Anker, Daly, JK, Jackery, Bluetti, JBD MOSFET) is confirmed by reading the device back. A write the device did not confirm is shown as an error (`NotConfirmed`).
- A rotating log file that records every control write and the device's confirmation, with `log` and `config` commands.
- GUI settings are kept in a config store, seeded once from the settings file.
- A headless walk of the app on the simulator.
- Every backend is tested against recorded or documented traffic.
- An AUR package, `battery-control-bin`, with the udev rules.

### Fixed
- The AUR package now lists the window libraries it loads at run time in its depends. Without them the window panicked at start on a clean Arch install.

## [0.2.1] - 2026-12-07

### Added
- A Linux `.deb` package, with the udev rules installed to `/usr/lib/udev/rules.d/`.
- Udev rules for FTDI, CH340, CP210x and CDC ACM serial and RS485 adapters, so the logged in user gets the device without a group or root. The `.deb` and the Linux archive both carry them.

## [0.2.0] - 2026-12-01

### Added
- An Android build of the window for phones and tablets, with Bluetooth LE, USB serial and RS485 adapters (CDC ACM, FTDI, CH340, CP210x), a permission screen, and a signed APK and Play bundle from the release job.
- An iOS build of the window, with Bluetooth LE through CoreBluetooth, a Bluetooth state card on the device list, and a release script that builds the signed ipa on the Mac.
- A phone layout: the device list and the battery each get the whole screen, with Back to go between them.
- USB serial chip drivers behind a pty bridge, so CDC ACM, FTDI, CH340 and CP210x adapters work without the operating system driver.
- The Bluetooth scan can be switched off from the device list, and serial ports can be given by name instead of probed.
- Demo devices can be switched on from the device list, and there is now a demo power station too.
- Text fields stay above the soft keyboard while typing, and the window keeps its state across Android configuration changes.
- The Play Store and App Store listings, privacy policy, screenshots, icons and release scripts are in the repo.

### Fixed
- The activity lookup and the Bluetooth permission states on Android read back correctly, and a settings write keeps its reply instead of blocking the update loop.
- The focused text field no longer loses keystrokes to the keyboard handling, and the jktool example builds again.
- Workspace clippy warnings in the Anker crypto, JK BMS, PACE and Seplos parsers.

## [0.1.2] - 2026-11-25

### Fixed
- The window opens with the wgpu renderer and checks at startup that it draws, so it no longer opens blank on machines where the OpenGL renderer fails.
- The jktool example builds again, and the Pylontech example only builds with the pylontech-cli feature.

### Changed
- Every release now includes a source archive with its checksum.

## [0.1.1] - 2026-10-31

### Changed
- egui and eframe 0.37, which keeps the window running on Wayland when its workspace is hidden.

## [0.1.0] - 2026-10-19

### Added
- A desktop window (`battery-control`) over the same `Battery` trait. It scans Bluetooth, and
  USB serial ports when asked, then shows charge, voltage, current, power, every cell with its
  balancing flag, temperatures, ports and alarms, with a history plot.
- Switches the charge and discharge MOSFETs, the balancer and the output ports, writes settings
  (toggles, pickers and bounded number fields) and runs the pairing flow for devices that need
  it. Pairing starts on connect.
- Readings stream in as the device pushes them where the backend can, and are polled every two
  seconds where it cannot. Switches change on click and settle when the device confirms.
- `--demo` opens a made-up 16 cell pack, and `--version` prints the version, which the bench
  suite reads.
- Releases carry `.tar.gz` and `.zip` archives with sha256 files, a macOS `.dmg` and a Windows
  `.msi` for each target.

### Fixed
- Anker SOLIX C1000 Gen 2: the AC and DC output switches go through the secure channel after
  pairing. Sent over the plain channel the device acknowledged them and did nothing.
- Anker SOLIX: a settings or output write returns at once. The telemetry subscribes that follow
  are sent by the update stream instead of the write sleeping for them.
