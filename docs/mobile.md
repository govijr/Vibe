# Vibe Mobile

The phone app isn't published to the App Store or Play Store: you build it from source and install it on your own phone.

## Get the app

The quickest way is to let your agent do it. In Vibe, open the command palette, choose **Pair a phone…**, and click **Build it with the agent**. That sends [`mobile/AGENT_BUILD.md`](../mobile/AGENT_BUILD.md) to the agent in the current conversation; it checks your tools, asks which phone, sets a bundle identifier of your own, builds a release build, installs it, and builds the Tailscale helper. It stops to ask whenever it needs you (signing in Xcode, plugging in the phone). **Copy instructions** puts the same text on the clipboard for any other coding agent.

To do it by hand:

1. Install Bun and Go 1.24+, plus Xcode (iPhone) or the Android SDK and a JDK 17+ (Android).
2. In `mobile/`, run `bun install`.
3. Replace `com.example.vibemobile` with an identifier of your own: `PRODUCT_BUNDLE_IDENTIFIER` in `mobile/ios/NitroUI.xcodeproj/project.pbxproj`, or `applicationId` in `mobile/android/app/build.gradle.kts`.
4. iPhone: open `mobile/ios/NitroUI.xcodeproj` in Xcode and choose your team under Signing & Capabilities. A free Apple ID works, but its builds stop launching after 7 days.
5. Find the phone with `xcrun devicectl list devices` or `adb devices`, then run `bun run ios --device <UDID> --release` or `bun run android --device <serial> --release`. If the iOS build fails on signing, run it from Xcode instead, after setting Product > Scheme > Edit Scheme > Run > Build Configuration to Release. Always build with `--release`: a debug build opens NitroUI's **Dev Servers** screen and waits for `bun run start` instead of showing Vibe.
6. Build the Tailscale helper: `(cd host/tailscale && go build -o ~/.gx/host/vibe-tailnet .)`. Install Tailscale on the phone and sign in with the same account.

## Pair

**Pair a phone…** (command palette, or Settings → Phone) starts Vibe Host, asks whether it should start when you log in, and pairs a new phone. It shows a QR code holding a `vibe://pair?host=…&code=…` link: tap **Scan QR code** in the phone app and point it at the code. **Copy link** gives you the same link to paste into the app's **Paste pairing link** field instead (the iOS Simulator has no camera). Scanning with the system Camera app doesn't open Vibe: the app doesn't handle `vibe://` links. The link works like a password; the dialog forgets it when it closes, and **Remove** revokes a paired phone at once.

Within a few seconds of the first pairing, the host opens its phone listener and starts `vibe-tailnet`, found beside the `gx` executable or at `~/.gx/host/vibe-tailnet`. On first run the dialog shows **Sign in to Tailscale**; after signing in, turn on HTTPS certificates in the Tailscale admin console. The QR code switches to the tailnet address on its own. If you build the helper while Vibe Host is running, the host starts it within a few seconds. Rebuild the helper whenever you update Vibe: the host passes it flags older helpers don't know.

Without Tailscale, the link points at `http://127.0.0.1:47821`, which only the iOS Simulator on the same Mac can reach.

**Start Vibe Host when you log in** writes `~/Library/LaunchAgents/dev.gx.vibe-host.plist` on macOS, or `~/.config/autostart/vibe-host.desktop` on Linux, running `gx host serve --local`. The phone can then reach the computer while Vibe is closed. Choosing No removes the item; it doesn't stop a host that's already running.

## From the command line

`gx host pair phone` prints a credential (`label.token`) for the app's **Enter address instead** form, and `gx host revoke phone` revokes it. To run the host without the desktop: `gx host serve --tailscale /path/to/vibe-tailnet --terminal /path/to/project`. Omit the project paths to load saved local workspaces.

## API

The app and the host speak the Vibe protocol: see [protocol.md](protocol.md) for every method, the change feed, and the caching rules. In short, `POST /v1/call` accepts a method and JSON arguments, file reads use `GET /v1/file?project=ID&path=RELATIVE_PATH`, and `GET /v1/changes` is a long poll that says which data changed. All endpoints require a paired-device bearer credential.

The app keeps everything it fetches on the phone, so it opens straight into your last project with the last data it saw, and refetches only what the change feed reports. The pairing is kept in the iOS Keychain (on Android, in the app's private storage); **Disconnect** forgets it and the cache. For local scripts, set `VIBE_HOST_TOKEN` to a pairing credential, then use `gx host call projects.list`. `gx host mcp` exposes the host operations as an MCP tool.

Desktop-started conversations are journaled by Vibe Host and use the same chat operations. The host the desktop starts listens for phones only after a device is paired.

### UI preview with sample data

On the connection screen, tap **Explore UI with sample data** to inspect the mobile app without a host. If already connected, the same option is available under Projects. Tap the preview banner to exit and return to the previous connection. Preview projects, chats, replies, files, branches, and the terminal are simulated in memory; terminal input does not run commands. The preview does not change the saved pairing, server cache, or normal project and agent preferences. Preview changes are discarded on exit.
