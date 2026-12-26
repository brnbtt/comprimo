# How comprimo works

The technical side of [comprimo](../README.md): how it picks quality and speed, where ffmpeg comes
from, the sounds, the command line and how to build it.

- [The progress window](#the-progress-window)
- [The settings window](#the-settings-window)
- [Haptics](#haptics)
- [Speed](#speed)
- [How it keeps quality as high as possible](#how-it-keeps-quality-as-high-as-possible)
- [ffmpeg](#ffmpeg)
- [Install details](#install-details)
- [Command line](#command-line)
- [Building](#building)

## The progress window

Progress is shown as the file being *built*: small blocks launch from the bottom-left corner, arc
across with a little spin and stack into a 4-row grid that fills from right to left, column by
column, bottom to top. When the last block lands, a scan runs across the finished grid, popping
each column in turn, and the final size appears as it completes.

## The settings window

Installing, updating, settings and uninstalling all happen in one window (440 × 544) that never changes
size. Its two sections close to one line and make room for each other, so up to 15 sizes fit without
scrolling. Everything can be reached with the keyboard: `Tab` moves, `Enter` or `Space` presses, `↑` and
`↓` change a size, `Esc` cancels. If Windows' **Animation effects** are off, nothing in it moves.

## Haptics

comprimo gives dry, tactile sound feedback while it works (you can turn it off in settings → haptics):

| Moment | Cue |
|---|---|
| Compression or installing starts | two quick, dry taps |
| A block lands (when installing: a column of blocks) | a tiny, dry tap, slightly different every time and panned to where it lands |
| A column of 4 fills up | a slightly fuller tap, so the build has a tap-tap-tap-tock rhythm |
| Came out too big, retrying | three quick falling clicks as the extra blocks drop away |
| Done | the finishing scan: one click per column, rising in pitch from left to right, ending in a crisp snap |
| Already small enough | a solid "thunk" and a "snap", like a case closing |
| Installed / updated | a short rising run of clicks that snaps into place |
| Error / cancel | two soft dull thuds / a single low thud |
| File copied | a tiny "tick-tick" |

Every sound is synthesized in code (`src/sound.rs`): no audio files. Run `comprimo sounds` to hear them all.

## Speed

comprimo always takes the fastest route your PC has:

1. **Graphics card first.** If your PC has a hardware video encoder (NVIDIA NVENC, Intel Quick Sync
   or AMD AMF, in that order), comprimo uses it. It's several times faster than the CPU and leaves
   the CPU free.
2. **Otherwise the CPU**, using two-pass x264 at its `fast` preset: quick, and still precise about
   the size.

The graphics card is checked by test-encoding a few frames of the actual video with the actual
settings (about 0.2 s), so missing GPUs and old drivers are caught up front. If a GPU encode fails
midway, comprimo falls back to the CPU.

Measured on an i9-14900K + RTX 4080 SUPER, 1 minute of 1080p60 → 20 MB:

| Route | Time |
|---|---|
| Graphics card (NVENC) | 4.8 s |
| Processor (x264 `fast`) | 10.8 s |

Set `COMPRIMO_ENCODER=x264|nvenc|qsv|amf` to force an encoder.

## How it keeps quality as high as possible

1. **Budget:** the target size (with about 4% kept free for container overhead) is divided by
   the video's length to get a total bitrate.
2. **Audio first:** AAC at 32–160 kbps depending on the budget, and never more than the source's
   own audio bitrate.
3. **Resolution and frame rate:** a low bitrate spread over a high resolution looks blocky, so
   comprimo picks the largest size that still gets enough *bits per pixel*. It steps down
   1440p → 1080p → 720p → 540p → 480p → 360p → 240p. It keeps 60 fps down to 720p before
   dropping to 30 fps. It never upscales, and it handles portrait/rotated phone videos.
4. **H.264** (High profile, `yuv420p`, `+faststart`) so it plays everywhere: on the graphics card with
   its highest-quality multipass settings, or two-pass x264 on the CPU (see [Speed](#speed)).
5. **Verification:** if the result is still over the limit (grainy or noisy footage can throw off
   two-pass rate control), it retries. First it switches to adaptive single-pass encoding, then
   lowers the bitrate, then the resolution.

If a video simply can't fit (for example a 2-hour movie into 10 MB), it tells you instead of
producing something unwatchable.

## ffmpeg

comprimo uses only `ffmpeg.exe`. On install it downloads, in order:

1. **The slim build** from this repo's [`ffmpeg` release](https://github.com/brnbtt/comprimo/releases/tag/ffmpeg)
   (about 7.5 MB download, 19 MB on disk). It's built by [`ffmpeg-slim/build.sh`](../ffmpeg-slim/build.sh) and only
   includes what comprimo needs: decoders for common formats (H.264, HEVC, AV1, VP9, ProRes, …),
   x264 + AAC encoding, the NVENC / Quick Sync / AMF hardware encoders and MP4 output.
2. **gyan.dev's essentials build** (`.7z`, about 34 MB) as a fallback.
3. **BtbN's build** (about 200 MB) as a last resort.

If nothing at all arrives for 10 seconds, or the connection drops, the download picks up where it stopped (or
starts over if the server can't resume). After two retries without getting further it says so and lets you
try again. There's no limit on the total time, so a slow download that keeps moving is never cut off.

If you already have an ffmpeg with libx264 on your `PATH`, it's used when comprimo's own copy is
missing.

## Install details

- Everything lives in `%LOCALAPPDATA%\Programs\comprimo` (the app, its icons, ffmpeg and
  `config.json`), so uninstalling is a single folder delete.
- The right-click entries are registered per user under
  `HKCU\Software\Classes\SystemFileAssociations\.<ext>\shell\comprimo` for mp4, mkv, mov, avi,
  webm, wmv, flv, m4v, mpg, mpeg, ts, mts, m2ts, 3gp and ogv.
- An entry in **Settings → Apps** (`HKCU\...\Uninstall\comprimo`) handles uninstalling.
- comprimo opts out of legacy DLL injection, so game overlays (RivaTuner / MSI Afterburner, Discord,
  Steam) don't draw FPS counters over its windows.

## Command line

```
comprimo                                  open setup / settings
comprimo compress [--size MB] <video>     compress (opens progress window)
comprimo install [--quiet]                installs right away, showing progress
comprimo uninstall [--quiet]              asks first; Windows Settings starts this one
comprimo sounds                           play every haptic sound
```

Settings are stored in `%LOCALAPPDATA%\Programs\comprimo\config.json`:

```json
{
  "default_mb": 20.0,
  "presets": [
    { "name": "small", "mb": 10.0 },
    { "name": "medium", "mb": 25.0 },
    { "name": "large", "mb": 50.0 }
  ],
  "sounds": true
}
```

Sizes use 1 MB = 1,000,000 bytes, so they stay safely under limits that use either convention.

## Building

Requires [Rust](https://rustup.rs) (stable, MSVC toolchain).

```
cargo build --release                           # → target\release\comprimo.exe
cargo test                                      # unit tests
cargo test --release -- --ignored --nocapture   # real encodes (needs ffmpeg on PATH)
```

To try a change next to an installed comprimo without touching it, build a preview. It has its own folder,
registry names and right-click entry ("comprimo preview"), and uninstalls like the real one:

```
cargo build --release --features preview
```

Set `COMPRIMO_PREVIEW_NAME` while building to give it another name, so two previews can live side by side.

The slim ffmpeg is built on Linux (or WSL) with mingw-w64:

```
bash ffmpeg-slim/build.sh                       # → ffmpeg-slim/out/comprimo-ffmpeg-win64.zip
```

### Releasing

| Workflow | Trigger | Result |
|---|---|---|
| `.github/workflows/ffmpeg-slim.yml` | manual, or changes to `build.sh` | Builds the slim ffmpeg and uploads it to the `ffmpeg` release |
| `.github/workflows/release.yml` | pushing a `v*` tag | Tests, builds `comprimo.exe` and creates a release |

Bump `version` in `Cargo.toml`, then push an annotated tag (its message becomes the release notes):

```
git tag -a v0.1.1 -m "What's new…"
git push origin v0.1.1
```

### Layout

| File | Purpose |
|---|---|
| `src/main.rs` | Command-line dispatch |
| `src/encode.rs` | Planning resolution/bitrate, choosing the encoder, 2-pass encoding and retries |
| `src/gpu.rs` | GPU encoder detection and settings (NVENC, Quick Sync, AMF) |
| `src/probe.rs` | Reads duration/resolution/rotation/audio from `ffmpeg -i` |
| `src/ffmpeg.rs` | Finding or downloading ffmpeg |
| `src/install.rs` | Registry: right-click menu and Apps & Features entry |
| `src/ui.rs` | Progress window (egui) and background jobs |
| `src/settings.rs` | Settings window: sizes, installing, updating and uninstalling |
| `src/motion.rs` | Values that glide instead of jumping |
| `src/preview.rs` | Scripted screenshots and recordings, only in preview builds |
| `src/blocks.rs` | The block-building progress animation |
| `src/theme.rs` | Colors, fonts and custom widgets |
| `src/sound.rs` | Synthesized audio cues |
| `src/icon.rs` | The app icon (a "c" made of blocks) and the menu glyphs, drawn in code |
| `build.rs` | Embeds the icon and version info in the exe |
| `src/win.rs` | Win32 helpers (clipboard, window icons and frame, message boxes, job object, blocking game overlays) |
