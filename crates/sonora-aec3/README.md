# sonora-aec3, vendored

This is `sonora-aec3` 0.3.0, the echo canceller of [`sonora`](https://github.com/dignifiedquire/sonora),
a pure-Rust port of WebRTC's audio processing, vendored into the CrossFX tree. It is BSD-3-Clause,
not the workspace's AGPL. The published crate ships no licence file; `LICENSE` is the project's, as
`sonora` 0.3.0 ships it. It keeps its name and version because `[patch.crates-io]`, in the root
`Cargo.toml` and in `apo/Cargo.toml`, puts it in the place of the registry's crate under `sonora`.

The rule for this copy: the source stays as close to upstream as it can, so that a future upstream
diff still applies, and **every change is marked `// crossfx:` in the source**. `diff -ru` against
the registry's `sonora-aec3-0.3.0/src` shows those changes and nothing else.

## Taking a newer upstream

Replace `src/` with the new release's, apply the change again if upstream has none of its own, and
set the version here. If upstream has fixed it, delete this folder and both `[patch.crates-io]`
entries, and regenerate `THIRD-PARTY-NOTICES.txt`.

Nothing says by itself that a new release is out or that this one has a published vulnerability:
`cargo audit`, which CI runs over both lockfiles, looks up the packages of a registry only, and this
copy has no `source` line in them. Look at the releases of `sonora` and at the RustSec advisories
for `sonora-aec3` by hand when the dependencies are updated.
