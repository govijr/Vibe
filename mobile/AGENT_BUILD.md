Build the Vibe phone app from source and install it on my phone. It isn't published to the App Store or Play Store, so a build on this computer is the only way to get it. Work through these steps, tell me what you're doing as you go, and stop to ask me whenever a step needs my decision or my hands.

1. Find the source. The app lives in the `mobile/` folder of the Vibe repository (https://github.com/govijr/agent-phone-v2). If the current workspace is that repository, use it. Otherwise ask me where my copy is, or offer to clone it into a folder I choose.

2. Ask me which phone: iPhone or Android. iPhone builds need a Mac.

3. Check the tools, and tell me how to install whatever is missing rather than installing system software yourself:
   - Everyone: Bun (`bun --version`) and Go 1.24 or later (`go version`).
   - iPhone: Xcode with its command line tools (`xcodebuild -version`). The phone must be connected by cable or on the same Wi-Fi, unlocked, with Developer Mode on (Settings > Privacy & Security > Developer Mode).
   - Android: Android Studio or the Android SDK with `adb` on PATH, and a JDK 17 or later. The phone needs USB debugging on (Settings > Developer options).

4. In `mobile/`, run `bun install`.

5. Find the phone:
   - iPhone: `xcrun devicectl list devices`, and use the phone's UDID (the identifier column).
   - Android: `adb devices`, and use its serial.
   If nothing shows up, help me get the phone recognized before going further.

6. Give the app an identifier that is mine. It ships as `com.example.vibemobile`, which signing rejects. Ask me for a reverse-DNS name (suggest `com.<my-name>.vibe`) and replace `com.example.vibemobile`:
   - iPhone: `PRODUCT_BUNDLE_IDENTIFIER` in `mobile/ios/NitroUI.xcodeproj/project.pbxproj`.
   - Android: `applicationId` in `mobile/android/app/build.gradle.kts` (leave `namespace` and the Kotlin package alone).

7. iPhone only: signing. The project uses automatic signing but has no team. Ask me to open `mobile/ios/NitroUI.xcodeproj` in Xcode, select the NitroUI target, open Signing & Capabilities, and pick my team (a free Apple ID works; its apps stop launching after 7 days until rebuilt). Wait until I say it's done. Don't touch my keychain or certificates.

8. Build and install a release build:
   - iPhone: `bun run ios --device <UDID> --release`. Always pass `--release`: a debug build opens a Dev Servers screen and waits for a development server instead of showing the app. If it fails on signing or provisioning, show me the error, then let me run it from Xcode: first set Product > Scheme > Edit Scheme > Run > Build Configuration to Release (Xcode's default Debug build shows the Dev Servers screen), choose my phone as the destination, and press Run. The first launch may need me to trust the developer under Settings > General > VPN & Device Management.
   - Android: `bun run android --device <serial> --release`.

9. Build the Tailscale helper so the phone can reach this computer from anywhere: from the repository root, `(cd host/tailscale && go build -o ~/.gx/host/vibe-tailnet .)`. The command prints nothing when it succeeds; Vibe Host starts the helper a few seconds later. Tell me Tailscale must also be installed and signed in on the phone, with the same account.

10. Finish by telling me to open Vibe's command palette, choose "Pair a phone…", then tap Scan QR code in the phone app and point it at the code (or use Copy link and paste it into the app). Don't pair the phone yourself, and don't print or store any pairing credential.

If a step fails, show me the important part of the error and suggest a fix. Don't change the app's source code beyond the identifier in step 6 unless I agree.
