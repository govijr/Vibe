# Releasing gx

gx is closed source. This repository is private, and everything users download
comes from [`govijr/gx-releases`](https://github.com/govijr/gx-releases), a public
repository that holds only a README and releases. **Never push source there.**

## Updates

gx updates itself on macOS, Windows and Linux (AppImage) through
[Velopack](https://velopack.io). Installed builds check the GitHub Releases of
`govijr/gx-releases` when gx opens and every 6 hours. If a check fails, gx tries
again 5 minutes later. A newer version shows a notice in the window's bottom right
corner: **Update** downloads it, then **Restart** installs it. A downloaded update
is otherwise applied the next time gx starts. Closing the notice hides that version
until gx reopens. **Check for Updates…** in the macOS gx menu shows its result there.

To see the notice in a development build, run gx with `GX_SHOW` set to
`update-available`, `update-downloading`, `update-ready` or `update-failed`. These
previews never check for updates, and their buttons don't download or install anything.

- Velopack pack id: `gx`; bundle ID / Windows AUMID: `dev.gx.app`
- Channels, one per OS and architecture: `osx-arm64`, `osx-x64`, `win-x64`,
  `linux-x64`. All of them live in the same GitHub release.
- The app reads only **published, non-pre-release** releases. A release marked
  pre-release or left as a draft is invisible to installed copies.
- `vpk` (CLI) and the `velopack` crate are pinned to the same version,
  `1.3.39-g8d2844f` (Cargo.toml and `.github/workflows/desktop.yml`).

Development builds (`cargo run`), the `.deb` and the tarballs are not Velopack
installs, so they never check for updates. Copies of 0.1.0 predate the updater
and must be reinstalled once. So must copies of 0.2.1, which look for updates in this
private repository and can't find them.

The repository is named in `src/updates.rs`, `.github/workflows/desktop.yml` and
`site/api/invite.ts`. Installed copies keep using the one they were built with, so
don't rename it, delete it or make it private.

## One-time setup

1. Create the **public** repository `govijr/gx-releases` and push its README.
   GitHub can't create releases in a repository without commits.
2. Create a fine-grained personal access token limited to `govijr/gx-releases`,
   with **Contents: Read and write**. Note when it expires.
3. Add it to **this** repository as the secret `RELEASES_TOKEN`. This asks for the
   token, so it stays out of your shell history:

   ```sh
   gh secret set RELEASES_TOKEN -R govijr/agent-phone-v2
   ```

## Publishing a release

1. Bump `version` in `Cargo.toml`, run `cargo check` so `Cargo.lock` matches,
   commit both, and push to `master`.
2. Tag that commit `v<version>` and push the tag:

   ```sh
   git tag v0.2.2 && git push origin v0.2.2
   ```

The **Desktop builds** workflow then:

- checks the tag matches the Cargo version;
- on macOS, imports the Developer ID certificate into a temporary keychain,
  signs and notarizes the app through `vpk pack`, then signs, notarizes and
  staples the DMG and checks it with Gatekeeper (`spctl`);
- downloads the previous release per channel so `vpk` can build delta updates;
- in the `release` job, checks that `RELEASES_TOKEN` is set and that
  `govijr/gx-releases` is public and has a commit;
- runs `vpk upload github --merge --publish` for every channel into one
  **published** release in `govijr/gx-releases`, then attaches the DMGs, `.deb`,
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

## Invites

The website's `/invite` page works only with a personal signed link.
`site/api/invite.ts` checks the link, sets a 30-day cookie, and checks that cookie
before sending an installer. It relies on the installer names in its `FILES` list,
so update that list if they change.

**This protects the website, not the files.** Anyone who finds `gx-releases` can
still download gx from GitHub. A link also works for anyone it's forwarded to.

Set up once, from `site/`. This saves a new secret to `.env`, which Git ignores,
then copies it to Cloudflare without showing it:

```sh
grep -q '^INVITE_SECRET=' .env || printf '\nINVITE_SECRET=%s\n' "$(openssl rand -hex 32)" >> .env
grep '^INVITE_SECRET=' .env | cut -d= -f2 | npx wrangler secret put INVITE_SECRET
```

Keep that secret: changing it cancels every link and session. After updating
`waitlist.csv`, make the links with your website's address:

```sh
python3 scripts/make_invites.py --site https://YOUR-DOMAIN
```

This writes `invites.csv`, which Git ignores. Links last 60 days unless you pass
`--days`.

To email them, edit `scripts/invite_email.txt`, then:

```sh
python3 scripts/send_invites.py                                # preview only
python3 scripts/send_invites.py --only you@example.com --send  # yourself first
python3 scripts/send_invites.py --limit 10 --send              # the next 10 people
```

`invite_email.txt` makes both the HTML and plain-text versions. Use `# ` for the
headline (its `**bold**` part is orange), `## ` for headings, `- ` for numbered lists,
`**bold**`, and `---` before the footer, with a blank line between blocks. `{link}` goes
on its own and becomes the download card. The colours in `send_invites.py` copy the
landing page's dark theme, so change both together. The logo loads from the live
website's `/icon.png`, so keep that file. Update the app sizes for each release. Don't edit the email while an invite is unconfirmed, and send yourself a test
after every change.

**Invites are sent from `hello@govvi.fun`**, an AgentMail inbox on our own domain
(`INBOX` in `send_invites.py`). `agentmail.to` shares its reputation with other
senders, and a test invite from it went to spam. Keep the inbox's display name and
the email's sign-off consistent, and keep AgentMail's DNS records for `govvi.fun`.
All email to `@govvi.fun` addresses goes to AgentMail.

Sign-ups still go to the old `agentmail.to` inbox, which the website and
`export_waitlist.py` use, so keep it. Check `hello@govvi.fun` for replies and
unsubscribes.

Test on yourself first. `--again` with `--only` sends to someone already marked sent.
In Gmail, **Show original** should say PASS for SPF, DKIM and DMARC. Start with 10-20
emails a day, to the people most likely to open and reply, and increase slowly.

Before sending, the script checks that the live page is locked and accepts every
link in the batch, then asks you to type a confirmation. To send to yourself, join
the waitlist on the website before you export it and make the links.

- **Keep `invites-sent.csv`.** It's how the script knows who not to email again.
  Git ignores it, so back it up.
- If AgentMail doesn't confirm an email, run the script again within 20 hours without
  changing the email or `invites.csv`. After that, it holds that person: check
  AgentMail's sent messages, then add a row for them to the log with the status
  `sent` or `failed` (which sends again).
- When someone replies to unsubscribe, add them to `invites-skip.csv`, whose first
  line is `email`. The script also skips anyone AgentMail rejects, such as people on
  its block list.
- Check for bounces and complaints between batches. Pause above 2% bounces or 0.1%
  spam complaints. AgentMail's free plan allows 100 emails a day.

To block someone, run `npx wrangler secret put INVITE_BLOCKED` and enter their
`id` from `invites.csv`. Each time, enter every blocked id, separated by commas.

## App size

gx is built for speed, not size: don't trade performance for a smaller app. Two
things keep it smaller without changing how gx runs:

- The license notices are zipped.
- On macOS, `package.py` cuts vpk's universal `UpdateMac` down to the Mac being
  built for, before `vpk pack` copies and signs it. Packaging stops if it can't
  find it, or if a program in the finished app is for the wrong kind of Mac.

macOS builds print the installed size and the biggest files. The download (the
DMG) is compressed, so it's much smaller than the installed app.

## License files

`packaging/notices.py` writes `THIRD-PARTY-NOTICES.txt` and
`RUST-STANDARD-LIBRARY-NOTICES.html` for the platform being built, and
`package.py` puts them, zipped as `THIRD-PARTY-NOTICES.zip`, in every package: in `gx.app/Contents/Resources` on macOS,
next to the program on Windows and in the AppImage, and in `/usr/share/doc/gx` in
the `.deb` and tarball. Packaging fails if a dependency's license isn't in
`ALLOWED` or its text is missing. Review the license before adding it to `ALLOWED`.

MPL-2.0 crates must stay unmodified, or the modified source has to be published.

`packaging/EULA.draft.md` is a draft that doesn't ship. Once it's filled in and
reviewed, save the final text as `packaging/EULA.txt` and every package includes it.
gx doesn't ask users to accept it.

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
