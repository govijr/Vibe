# Reels layout development

From the repository root run:

```sh
python3 -m http.server 8765 --bind 127.0.0.1
```

Open http://localhost:8765/examples/reels/test/ and reload after editing
`src/reels.js`. The page approximates a narrow Instagram layout and does not
contain Instagram content or account data. It is useful for quick checks, but
is not proof that a change works on Instagram's current DOM.

To test against your signed-in feed without rebuilding on each script edit,
start a debug build once with:

```sh
GX_REELS_SCRIPT="$PWD/src/reels.js" cargo run
```

Open Reels. Changes to `src/reels.js` are applied to the open panel within
about a second. To test navigation or reload behavior, refresh the panel;
the override is applied again. The override is opt-in, reads a local file,
and is not active when the environment variable is unset.
