# Releasing gx

## Updates

gx updates itself on macOS, Windows and Linux (AppImage) through
[Velopack](https://velopack.io). Installed builds check the GitHub Releases of
`govijr/agent-phone-v2` at startup and every 6 hours, download the update in the
background, and offer **Restart Now** or **Later**. A postponed update is applied
the next time gx starts. **Check for Updates…** is in the gx menu.

- Velopack pack id: `gx`; bundle ID / Windows AUMID: `dev.gx.app`
- Channels, one per OS and architecture: `osx-arm64`, `osx-x64`, `win-x64`,
  `linux-x64`. All of them live in the same GitHub release.
- The app reads only **published, non-pre-release** releases. A release marked
  pre-release or left as a draft is invisible to installed copies.
- `vpk` (CLI) and the `velopack` crate are pinned to the same version,
  `1.3.39-g8d2844f` (Cargo.toml and `.github/workflows/desktop.yml`).

Development builds (`cargo run`), the `.deb` and the tarballs are not Velopack
installs, so they never check for updates. Copies of 0.1.0 predate the updater
and must be reinstalled once.

## Publishing a release

1. Bump `version` in `Cargo.toml`, commit, and push to `master`.
2. Tag that commit `v<version>` and push the tag:

   ```sh
   git tag v0.2.0 && git push origin v0.2.0
   ```

The **Desktop builds** workflow then:

- checks the tag matches the Cargo version;
- on macOS, imports the Developer ID certificate into a temporary keychain,
  signs and notarizes the app through `vpk pack`, then signs, notarizes and
  staples the DMG and checks it with Gatekeeper (`spctl`);
- downloads the previous release per channel so `vpk` can build delta updates;
- in the `release` job, runs `vpk upload github --merge --publish` for every
  channel into one **published** release, then attaches the DMGs, `.deb`,
  tarballs and checksums.

Every desktop job must pass for the release job to run.

To check signing and notarization without publishing, open **Actions >
Desktop builds > Run workflow** and tick **sign**. The signed DMG appears in that
run's `gx-macos-*` artifacts.

## macOS signing secrets

Set these repository secrets (Settings > Secrets and variables > Actions, or
`gh secret set NAME`). Never commit them or paste them into chat.

| Secret | What it is |
|---|---|
| `MACOS_CERTIFICATE_P12` | The **Developer ID Application** certificate and its private key, exported from Keychain Access as `.p12`, base64-encoded |
| `MACOS_CERTIFICATE_PASSWORD` | The password chosen when exporting that `.p12` |
| `MACOS_SIGN_IDENTITY` | The identity name, e.g. `Developer ID Application: <Name> (<TEAMID>)` (`security find-identity -v -p codesigning` lists it) |
| `APPLE_API_KEY_P8` | Contents of an App Store Connect API key file (`AuthKey_<id>.p8`) |
| `APPLE_API_KEY_ID` | That key's ID |
| `APPLE_API_ISSUER_ID` | The issuer ID shown above the keys list |

Export the certificate: Keychain Access > login > My Certificates > right-click
**Developer ID Application: ...** > Export, as `.p12` with a password. Then:

```sh
base64 -i Certificates.p12 | gh secret set MACOS_CERTIFICATE_P12
gh secret set APPLE_API_KEY_P8 < AuthKey_XXXXXXXXXX.p8
```

Create the API key in App Store Connect > Users and Access > Integrations >
App Store Connect API > Team Keys, with the **Developer** role. Apple lets you
download the `.p8` only once. Delete the local `.p12` and `.p8` copies after
storing them.

The `.pkg` installer is skipped: it needs a separate **Developer ID Installer**
certificate. Set `GX_MACOS_SIGN_INSTALL_IDENTITY` to build it.

## Local packaging

`python3 packaging/package.py` builds the packages for the current OS into
`target/packages` (Velopack's output in `target/packages/velopack`). It passes
these to `vpk pack` and the DMG step when they are set:

- macOS: `GX_MACOS_SIGN_APP_IDENTITY`, `GX_MACOS_NOTARY_PROFILE` (made with
  `xcrun notarytool store-credentials gx-notary ...`; names need 3+ characters),
  `GX_MACOS_KEYCHAIN`, `GX_MACOS_SIGN_INSTALL_IDENTITY`.
- Windows: `GX_WINDOWS_AZURE_SIGN_FILE` (Azure Trusted Signing metadata JSON)
  or `GX_WINDOWS_SIGN_PARAMS` (signtool arguments).
- `GX_PREVIOUS_RELEASES_REPO`: a GitHub repository URL to download the previous
  release from, for delta updates.

## Not done yet

Windows builds are not Authenticode signed, so SmartScreen warns on first
install. Add Azure Trusted Signing (`GX_WINDOWS_AZURE_SIGN_FILE`) to the
Windows job when an account exists.
