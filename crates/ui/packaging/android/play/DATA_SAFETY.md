# App content answers

Answers for Policy, App content in the Play Console. Declarations are the owner's statements to Google; read them before ticking.

## Privacy policy

URL: `https://github.com/v0l/battery-control/blob/main/crates/ui/packaging/android/play/PRIVACY.md`

## App access

All functionality is available without special access. There is no login. Reviewers can use the demo devices: tick "show demo devices" on the first screen.

## Ads

No, the app has no ads.

## Content rating (IARC)

Category: Utility, productivity, communication or other.

| Question | Answer |
|---|---|
| Violence, sexuality, language, controlled substances, gambling | No |
| Users can interact or exchange content | No |
| Shares the user's location with other users | No |
| Allows purchases of digital goods | No |
| Unrestricted internet access (browser, search) | No |

Expected rating: Everyone, PEGI 3.

## Target audience

18 and over. It is a tool for people who own batteries, not for children.

## Data safety

| Question | Answer |
|---|---|
| Does the app collect or share any of the required user data types? | No |
| Is all user data encrypted in transit? | Not applicable, no data leaves the device |
| Do you provide a way for users to request that their data be deleted? | Not applicable, nothing is collected. Uninstalling or clearing the app's storage removes the pairings and settings kept on the phone |

Why "no data collected" is true:

- The app has no INTERNET permission, so it cannot send anything off the phone.
- Bluetooth LE and USB are used only to talk to the battery the user picks.
- Readings are shown and kept in memory only. Pairing keys and settings are written to the app's private files folder and never leave it.
- Bluetooth scanning is declared with `neverForLocation`; the app does not work out where the phone is.

## Advertising ID

No, the app does not use the advertising ID.

## Government, financial, health, news

Not applicable to all of them.

## Permissions and why they are needed

| Permission | Android versions | Why |
|---|---|---|
| `BLUETOOTH_SCAN` (`neverForLocation`) | 12 and later | Finds batteries nearby. Asked when the app first opens; the app explains and offers to ask again if refused |
| `BLUETOOTH_CONNECT` | 12 and later | Connects to the battery the user picks and reads and writes its settings |
| `BLUETOOTH`, `BLUETOOTH_ADMIN` | 11 and earlier | The old names for scanning and connecting |
| `ACCESS_FINE_LOCATION` | 11 and earlier only (`maxSdkVersion 30`) | Android 11 and earlier only allow a Bluetooth LE scan with location permission. The app never reads the location |
| USB host (feature, not a permission) | all | Talks to USB serial and RS485 adapters. Android asks the user to allow each adapter when it is first used |

Bluetooth and USB host are declared `required="false"`, so phones without them can still install the app and use the other one, or the demo devices.
