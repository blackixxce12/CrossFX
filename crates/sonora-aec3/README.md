# sonora-aec3, vendored

This is `sonora-aec3` 0.3.0, the echo canceller of [`sonora`](https://github.com/dignifiedquire/sonora),
a pure-Rust port of WebRTC's audio processing, vendored into the CrossFX tree. It is BSD-3-Clause,
not the workspace's AGPL. The published crate ships no licence file; `LICENSE` is the project's, as
`sonora` 0.3.0 ships it. It keeps its name and version because `[patch.crates-io]`, in the root
`Cargo.toml` and in `apo/Cargo.toml`, puts it in the place of the registry's crate under `sonora`.

The rule for this copy: the source stays as close to upstream as it can, so that a future upstream
diff still applies, and **every change is marked `// crossfx:` in the source**. `diff -ru` against
the registry's `sonora-aec3-0.3.0/src` shows those changes and nothing else.

## Changed: a lag that another filter contradicts is not reported (`src/matched_filter.rs`)

AEC3 looks for the echo's delay with five matched filters, each over another stretch of lags, and
reports the lag of the one with the smallest error. While a sustained or decaying tone plays, every
filter predicts it about equally well, whatever the true delay, and which one is best is chance.
After 20 such reports for one lag the delay moves there. If the sound then stops, the wrong delay
stays through the silence, and the next sound (a drum after a held chord) comes back as echo until
the delay is found again, 0.3 s to several seconds later. WebRTC's C++ picks the lag the same way.

Now the report is dropped when any filter whose lag lies more than 64 downsampled samples (16 ms)
from the best one's has an error under twice the best one's. The delay found before then stays as
it is. All filters are compared, those too whose peak lies at the edge and which may not win
themselves: with an echo a millisecond or two behind the far end, the right filter is one of those.

A broadband sound that repeats itself exactly every 80 to 300 ms (a drum loop, an alarm) also
matches at several lags, and without more its echo would never be found, or not found again
after the delay has changed. The filters differ, though: at a copy of a broadband sound the filter
has a sharp peak, while one that predicts a tone is spread out. So when the best filter and all
that contradict it have been sharp for 5 s on end (the largest tap holds over 1/16 of the energy),
the best one's lag is reported after all, as the registry's crate does at once.

Neither half does alone. With a plain limit of 5 s, a tone or a chord held longer than that moved
the delay again. With sharp filters but 1.5 s, or a count that a block without a contradiction
lowers in place of ending it, the delay went wrong again in recordings of ordinary music.

What it costs: the first delay, and a new one after the delay has changed, may be found later than
on the registry's crate, by those 5 s and more in a loop. Where the delay changes while a loop of
some 140 to 300 ms or one of beeps plays, more echo can stay than there until the loop ends.

`crates/crossfx-aec/tests/held_tones.rs` holds both sides: its chords fail on the registry's crate
and with a plain time limit, and its loops fail without the way out.

## Added: a bound on the echo by the microphone (`src/echo_path_bound.rs`)

Until the linear filter is of use or transparent mode has set in, AEC3 takes the residual echo to
be as loud as the far end and suppresses what is quieter. The HMM transparent mode needs about 2 s
of sounding far end without a converged filter, and a few converged blocks by chance put it back.
With headphones a voice over music that has just started was therefore lost: for 0.5 and 1 s in two
live recordings. Now the echo is taken to be no louder than the microphone allows: by band, its
level over the least the far end had at any lag of the last 0.36 s, plus 3 dB. The bound only
falls, until the delay changes. It is used in the residual echo estimate (`residual_echo_estimator.rs`)
with the HMM modes only; the legacy one stays as upstream has it.

The window is a trade: 0.16 s gives the voice back sooner, but let an echo 0.2 s late through.

## Added: `TransparentModeType::HmmHeadphones`

The HMM mode that starts, and starts again after a delay change, in the transparent state, for a
far end known to play in headphones. A converged filter ends it as before.

`crates/crossfx-aec/tests/headphones.rs` holds both.

## Taking a newer upstream

Replace `src/` with the new release's, apply the changes again if upstream has none of its own, and
set the version here. If upstream has fixed it, delete this folder and both `[patch.crates-io]`
entries, and regenerate `THIRD-PARTY-NOTICES.txt`.

Nothing says by itself that a new release is out or that this one has a published vulnerability:
`cargo audit`, which CI runs over both lockfiles, looks up the packages of a registry only, and this
copy has no `source` line in them. Look at the releases of `sonora` and at the RustSec advisories
for `sonora-aec3` by hand when the dependencies are updated.
