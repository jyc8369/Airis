# Airis iOS

An iPhone app that connects to the Airis relay ([Relay/API.md](../Relay/API.md)). It provides the conversation list, new conversations (choosing engine, model, and reasoning effort), conversation deletion, streaming answers, adding to a running task, stopping, and changing engine.

- iOS 27 or later, iPhone portrait. (To test on a Mac with only Xcode 26, add `IPHONEOS_DEPLOYMENT_TARGET=26.0` to the xcodebuild command.)
- No external libraries, except the bundled `Airis/Mermaid/mermaid.min.js` that draws diagrams offline.

## Build

1. Create the signing settings. `Local.xcconfig` is not uploaded to git.

   ```sh
   cp Config/Local.xcconfig.example Config/Local.xcconfig
   # Change the DEVELOPMENT_TEAM value to your own team ID
   ```

2. Open `Airis.xcodeproj` in Xcode 16 or later and run the `Airis` scheme on a device. If you pick the team ID in the Xcode screen, it is written to the project file, so set it with the file above instead.

The simulator builds without signing settings.

## Connecting

When you first open the app, the settings screen appears. Enter the server address (for example `http://100.64.0.1:8788`), tap "Test connection", then tap "Save and connect". Tailscale must be running on the phone. No authentication token is used. Access is limited only by the Tailscale address.

- `http` can be used only with a Tailscale address (`100.64.0.0/10`, written as an IP). Any other address requires `https`. This is enforced both in the app code (`ServerAddress`) and in the ATS settings (`Config/Info.plist`).
- Redirect responses to a different address are not followed, and the system proxy is not used.
- Only the server address is stored on the device (UserDefaults). A token that a build before 1.1 stored in the Keychain is deleted by the app on first launch.

## Notifications: they may not arrive

Push notifications (APNs) are not used. Notifications are local notifications that the app creates only after it checks for itself.

| Situation | Notification |
|---|---|
| The app is in view | Not created |
| Right after leaving the app, when the task finishes quickly (usually within about 30 seconds) | Arrives |
| Tasks that take longer | Arrives late, and only if iOS allows background refresh. It may arrive minutes to hours later, or never |
| The app is swiped closed in the app switcher | Does not arrive |
| "Background App Refresh" is off in Settings, or Low Power Mode is on | Tasks longer than about 30 seconds do not notify |
| Notification permission was denied | Does not arrive |
| Tailscale disconnected in the meantime, or a task was started on another device that the app does not know about | Does not arrive |

Whenever the app is reopened, it reads the latest state from the server again. For reliable notifications, APNs and server changes are required.

## Structure

| Path | Contents |
|---|---|
| `AirisCore/` | Swift package: address rules, API client, SSE parsing, models, screen state calculation, Markdown parsing |
| `Airis/` | SwiftUI app |
| `AirisUITests/` | Simulator UI tests |
| `tools/fake_relay.py` | Fake server for testing |
| `Config/` | Build settings and Info.plist |

## Tests

```sh
cd AirisCore && swift test
```

The UI tests run by starting the fake server on a Tailscale address (the only range where http is allowed). If the server value is not set, they are skipped.

```sh
python3 tools/fake_relay.py --host 100.64.0.1 --port 8796

TEST_RUNNER_AIRIS_TEST_SERVER=http://100.64.0.1:8796 \
  xcodebuild -project Airis.xcodeproj -scheme Airis \
  -destination 'platform=iOS Simulator,name=<simulator name>' test
```

In DEBUG builds, if the `AIRIS_TEST_SERVER` environment variable is set at run time, the app connects directly to that address (without saving it). Release builds do not have this.
