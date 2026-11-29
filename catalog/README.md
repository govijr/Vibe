# Built-in catalog

`index.json` is the copy of the [gx-extensions](https://github.com/govijr/gx-extensions) catalog built into gx, shown when GitHub can't be reached. Add new extensions in that repository, then copy its `index.json` here when releasing. Files an entry ships (its `files` list) also need a line in `BUNDLED_FILES` in `src/extensions.rs`; `cargo test extensions` checks both.
