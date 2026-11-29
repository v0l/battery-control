# App Privacy answers

Answers for App Store Connect, App Privacy. They are the owner's statements to Apple; read them before publishing.

## Privacy policy URL

`https://github.com/v0l/battery-control/blob/main/crates/ui/packaging/ios/store/PRIVACY.md`

## Data collection

| Question | Answer |
|---|---|
| Do you or your third party partners collect data from this app? | No, we do not collect data from this app |

After saving, press Publish: "Data Not Collected" must be published, not only saved.

Why "no data collected" is true:

- The app has no account, no analytics, no ads, no crash reporting and no third party SDKs.
- It makes no network requests. Bluetooth LE is used only to talk to the battery the user picks.
- Readings are shown and kept in memory only. Pairing keys and settings are written to the app's own Application Support folder and never leave the device.
- It does not use location, and Bluetooth is not used to work out where the device is.

## Tracking

No. The app does not track users and does not use the advertising identifier, so there is no App Tracking Transparency prompt.

## Permissions the app asks for

| Info.plist key | Shown to the user | Why |
|---|---|---|
| `NSBluetoothAlwaysUsageDescription` | Battery Control uses Bluetooth to find your batteries and power stations and to read and control the one you pick. It talks to no other device. | Scanning for and connecting to the user's own battery |
| `NSBluetoothPeripheralUsageDescription` | the same text | Older iOS versions read this key |

iOS asks for Bluetooth the first time the app opens. If the user says no, the app shows a "bluetooth not allowed" card with an "open settings" button, and the demo devices still work.

## Age rating questionnaire

Every content question: None. Unrestricted web access: No. Gambling: No. Contests: No. User generated content: No. Result: 4+.
