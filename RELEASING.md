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

## Building a release

Increment the Cargo package version and tag `v<version>`. On each OS:

```sh
python3 packaging/package.py
```

Velopack's output lands in `target/packages/velopack`. To get small delta
updates, first download the previous release into that folder:

```sh
vpk download github --repoUrl https://github.com/govijr/agent-phone-v2 --channel <channel> -o target/packages/velopack
```

Then upload each channel to the same release:

```sh
vpk upload github --repoUrl https://github.com/govijr/agent-phone-v2 --token <token> --channel <channel> -o target/packages/velopack --tag v<version> --releaseName "gx <version>" --merge --publish
```

Also attach the DMGs, `.deb`, tarballs and checksum files to that release.

## Signing

`package.py` passes these to `vpk pack` when they are set:

- macOS: `GX_MACOS_SIGN_APP_IDENTITY` (Developer ID Application),
  `GX_MACOS_SIGN_INSTALL_IDENTITY` (Developer ID Installer),
  `GX_MACOS_NOTARY_PROFILE` (a `xcrun notarytool store-credentials` profile),
  `GX_MACOS_KEYCHAIN`.
- Windows: `GX_WINDOWS_AZURE_SIGN_FILE` (Azure Trusted Signing metadata JSON)
  or `GX_WINDOWS_SIGN_PARAMS` (signtool arguments).

Without them, macOS builds are ad hoc signed and Windows builds are unsigned, so
Gatekeeper and SmartScreen will warn. Keep certificates, notary credentials and
the GitHub token in protected GitHub Actions secrets, never in the repository.

## Not done yet

The desktop workflow builds and uploads Actions artifacts only. Still to add:
a tag-triggered release job (download previous release, sign and notarize,
`vpk upload github`, sign and notarize the DMG), and Developer ID / Windows
signing credentials.
