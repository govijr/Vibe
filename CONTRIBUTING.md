# Contributing to Vibe

Thanks for helping. This guide covers how to report problems, propose changes and
get a pull request merged.

## Before you start

- **Bugs:** search the [existing issues](https://github.com/govijr/agent-phone-v2/issues)
  first, then open one with the bug template. Include your OS, Vibe version
  (**About Vibe**), the agent you use, and steps to reproduce.
- **Features and larger changes:** open an issue or discussion before you write code, so
  we can agree on the approach. Vibe aims for a clean, quiet interface, so some ideas
  may not fit even when they're good.
- **Small fixes** (typos, docs, obvious bugs) can go straight to a pull request.

## Development setup

```sh
git clone https://github.com/govijr/agent-phone-v2.git
cd agent-phone-v2
cargo run
```

See [docs/platforms.md](docs/platforms.md) for the toolchains and system libraries each
OS needs. The phone app has its own instructions in [docs/mobile.md](docs/mobile.md), and
the website lives in `site/` (`npm install && npm run dev`).

## Making a change

1. Fork the repository and create a branch from `master`.
2. Keep the change focused. One pull request should do one thing.
3. Format, lint and test (CI runs the tests on every platform):

   ```sh
   cargo fmt --all
   cargo clippy --all-targets
   cargo test --locked -- --test-threads=1
   python -m unittest discover -s packaging -p "test_*.py"
   ```

4. If you changed behavior, update the docs in `docs/`.
5. If you changed the UI, add screenshots or a screen recording to the pull request (see
   [UI changes](#ui-changes) below).
6. Open the pull request and fill in the template.

CI builds and tests macOS, Windows and Linux. Passing on one OS doesn't mean it works on
the others, so say which platforms you tested by hand.

## UI changes

Vibe is a UI/UX-focused project: how it looks and feels matters as much as what it does.
**Every pull request that changes the UI must include screenshots or a screen recording
of the change.** We won't review UI pull requests that don't have them.

- For visual changes, show **before and after** screenshots.
- For interactions, animations or flows, attach a short **screen recording**.
- If the change looks different in light and dark themes or on different platforms, show
  each one.

## Commit messages

Write a short summary line in the imperative ("Fix terminal resize on Wayland"), then
explain the *why* in the body when it isn't obvious.

## Licensing of contributions

Vibe is licensed under the [GNU General Public License v3.0 or later](LICENSE). By
submitting a contribution, you agree that it is licensed under the same terms and that
you have the right to submit it.

## Code of Conduct

Everyone taking part in the project must follow the [Code of Conduct](CODE_OF_CONDUCT.md).
