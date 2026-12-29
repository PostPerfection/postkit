# postkit

[![CI](https://github.com/PostPerfection/postkit/actions/workflows/ci.yml/badge.svg)](https://github.com/PostPerfection/postkit/actions/workflows/ci.yml)

Version 0.6 encodes JPEG 2000 via optional Grok FFI (`grok-ffi`). Tests without `grok-ffi` use the real disabled-feature path and do not require developer-local media.

Shared library for DCP Wizard, IMF Wizard, and DCP Doctor, common post-production functionality.

Written in Rust. MXF wrapping uses [asdcplib-rs](https://github.com/PostPerfection/asdcplib-rs) FFI bindings.

## Modules

| Module | Purpose |
|--------|---------|
| `accessibility` | Accessibility heuristic scan (CVAA, EAA, AODA, Ofcom); keyword-based, not a certified verdict |
| `audio_adjust` | Gain, fades and a loudness target applied to a finished sound |
| `burnin` | Subtitle/watermark burn-in |
| `certificate` | X.509 certificate generation and trust management |
| `colour` | Colour conversion via ffmpeg (Rec.709, P3, Rec.2020); wide-gamut/log spaces need a LUT. Also the DCI X'Y'Z' → sRGB display transform (`XyzToSrgb`, inverse of the DCDM encode) and an optional monitor-ICC path (`XyzToIcc`, `icc` feature) |
| `conform` | EDL, FCP7/Resolve XML (xmeml) and FCP X (fcpxml) timeline import and reel assembly (AAF not supported) |
| `cpl_annotation` | CPL annotation and revision metadata |
| `cpl_xml` | String-level CPL/OPL XML tag read/write helpers |
| `crossfade` | Equal-power PCM crossfade join (cos/sin gains, constant power) |
| `dashboard` | HTTP server exposing version and distribution analytics as JSON |
| `dcdm` | Digital Cinema Distribution Master creation and export; XYZ or P3-D65 mastering target |
| `dolby_vision` | Dolby Vision RPU, HDR10, HLG metadata handling |
| `edl_import` | EDL/FCP XML timeline parsing and import |
| `encode` | JPEG 2000 encoding pipeline (ffmpeg stream and TIFF sequence, through the linked grok) |
| `font_subset` | Subtitle font subsetting to a code-point set (640 KB embed limit) |
| `frame_compare` | Per-frame PSNR/SSIM and pooled VMAF via ffmpeg |
| `grok` | Grok codec detection and configuration |
| `grok_encoder` | Grok J2K encoder (FFI, multi-threaded, GPU-capable) |
| `hash` | SHA-1 / SHA-256 file hashing |
| `iab` | Immersive Audio Bitstream (ST 2098-2) frame parsing, DLC and PCM decode, and the bitstream checks of ST 2098-2, ST 429-18, ST 2067-201 and RDD 57 Profile 1 |
| `j2k` | JPEG 2000 codestream parsing, DCI validation, MXF frame extraction and bitrate analysis |
| `job_log` | Where a job's log sits, beside its package folder |
| `job_queue` | The job queue every wizard process runs, with its jobs file |
| `kdm_distribution` | A distributor's cinemas, screens, titles, bookings and issued KDMs: FLM import (ST 430-16 and 430-7), ISDCF Doc 5 certificate checks, formulation per screen, windows in the cinema's time zone, KDM and ZIP naming, SMTP delivery and resend, sqlite store, per-screen reissue after an edit or a certificate change, certificate and DKDM expiry against each booking, bookings about to end |
| `kdm_store` | A directory of KDMs, and which one a composition plays with on a given player and time |
| `loudness` | Audio loudness measurement (EBU R128 with a short-term curve for the mix and for each channel, a true peak per 100 ms for each channel, Leq(m)) and gain adjustment |
| `mca` | SMPTE ST 377-4 Multi-Channel Audio label generation |
| `metadata_edit` | CPL/OPL metadata editor |
| `mid_side` | Mid-side stereo decode (M/S to L/R) in interleaved multi-channel buffers |
| `mxf_wrap` | MXF track file wrapping (picture, stereoscopic 3D, audio, Atmos); optional AES-128 essence encryption, MCA labels, HDR/WCG metadata |
| `atmos_sync` | the ST 430-14 sync signal on channel 14 of the main sound that a cinema processor locks an Atmos track to, written by the sound wrap and read back by `decode_atmos_sync_frame` |
| `otioz_import` | OpenTimelineIO zip bundle import |
| `package_library` | The DCPs under watched folders, read from their CPLs, with a stored verification verdict per package |
| `packaging` | Shared DCP/IMF CPL, PKL and ASSETMAP XML writers |
| `pipeline` | Full video-to-DCP streaming pipeline |
| `plugin` | Python plugin system with pre/post hooks |
| `preferences` | JSON preferences (XDG/AppData) |
| `preview` | Media preview and frame extraction. Plain-file ffplay path, plus a DCP-native path that resolves a DCP dir/CPL/MXF, decrypts encrypted picture essence in Rust (key from `KEYS.json` or hex), decodes J2K via ffmpeg and colour-manages X'Y'Z' → sRGB (or a monitor ICC). Not real-time: decodes to an intermediate first |
| `probe` | Media file probing (resolution, codec, duration) |
| `profiles` | Delivery profile presets |
| `prores` | ProRes detection and transcoding |
| `report` | HTML/JSON QC report generation |
| `rest_api` | Shared REST API server utilities |
| `screening_playlist` | A screening playlist of compositions and intermissions with optional start times, its JSON file, and when each row plays |
| `shell_completion` | Bash/Zsh/Fish/PowerShell completion generation |
| `subtitle_formats` | Subtitle input parsers to a styled-cue model (ASS/SSA, FCPXML, Matroska, PAC, Interop PNG), RTL shaping, line-wrap |
| `subtitle_retime` | Subtitle timing conversion between framerates; standalone SRT parser |
| `timecode` | SMPTE timecode and frame-rate math (drop-frame aware) |
| `trailer` | Theatrical trailer packaging (ratings card + leader concatenated ahead of content) |
| `transcode` | Cancellable ffmpeg runner and video to video transcode |
| `upmix` | Stereo to 5.1 upmix (DoM upmixer A/B, windowed-sinc FIR) |
| `version_tracker` | Content versioning database (delivery history) |
| `watch` | Watch folder loop that runs the wizard's `create` on each master once it stops changing, then moves it and its sidecars into `done/` or `failed/` |
| `watermark` | Burns a visible text mark into each frame (not forensic/invisible) |
| `wav_io` | WAV read/write to normalized interleaved f32 (shared DSP helper) |
| `webhook` | HTTP webhook notifications on job completion/failure |
| `xmldsig` | Enveloped XML-DSig sign/verify (SMPTE 430-3 profile) |

## Building

```bash
cargo build --release
cargo test
```

Cargo features: `grok-ffi` (J2K encoder), `async`
(tokio), `icc` (monitor-ICC display path in `preview`/`colour` and
`GrokPlayer::set_display_profile`, matrix-shaper RGB display profiles only, links
the system liblcms2 or builds the copy lcms2-sys bundles).
All off by default, except `ffmpeg` (in-process video decode).

The `ffmpeg` feature links the FFmpeg 9.1 LGPL libraries through ffmpeg-next
9, from a
[PostPerfection/ffmpeg-mpv-builds](https://github.com/PostPerfection/ffmpeg-mpv-builds)
release. Unpack the archive for the platform and point the build at it the way
its setup action does: on Linux and macOS put its `lib/pkgconfig` first on
`PKG_CONFIG_PATH` and its `lib` on `LD_LIBRARY_PATH` or `DYLD_LIBRARY_PATH`, on
Windows set `FFMPEG_DIR` to the unpacked directory and put its `bin` on `PATH`. bindgen needs libclang. CI installs v3.0.0
with `PostPerfection/ffmpeg-mpv-builds@v3.0.0`. On a box with a distro FFmpeg,
set `FFMPEG_DIR` on Linux and macOS too, so `$FFMPEG_DIR/lib` goes first on the
link path. postkit refuses libraries whose major versions differ from its
headers at the first decode.

A binary crate that links postkit adds `postkit-ffmpeg-link-search` as a
build-dependency by path (`postkit/ffmpeg-link-search`) and calls
`postkit_ffmpeg_link_search::emit_ffmpeg_link_search()` from its build.rs.
Cargo puts dependency link paths after the binary crate's own, and a pkg-config
crate that sorts before `ffmpeg-sys-next` can put `/usr/lib64` first, so
without it the binary links the distro FFmpeg.

`grok-ffi` links libgrokj2k (grok >= 20.4.3) found via pkg-config, so build and
install grok first (cmake, e.g. to `~/bin/grok`), then put its `lib/pkgconfig` on
`PKG_CONFIG_PATH` and its `lib` on `LD_LIBRARY_PATH`. CI does this in a cached
"Setup grok" step; see `.github/workflows/ci.yml`.

`excalibur` uses the excalibur codec instead of grok, and the two features
exclude each other. To build against a local checkout, pass
`--config 'patch."https://github.com/GeoLang/excalibur.git".excalibur.path="<checkout>/crates/excalibur"'`
to cargo. Its GPU plugin is built from excalibur's `extern/grok-gpu-plugin` with
`GPUP_BUILD_SHARED=ON` and is looked up as `libgpup.so` under `GRK_PLUGIN_PATH`,
or next to the executable when that is unset. The pipeline's encodes and the
player's full resolution decodes run on the device, and so do frames decoded
through `device_decode::DecodeBatch`. `grok_decoder::decode` runs on the CPU. The GPU tests run with `--features excalibur-gpu`.

The stills, sound, DCDM and Dolby Vision paths, the probes and the test fixtures
run the ffmpeg and ffprobe programs, 8 or later, from `PATH`, built with libzimg
for the `zscale` filter. Homebrew and conda-forge build without it. macOS CI
(and local macOS) uses the pinned arm64 9.0.1 zip from
`https://ffmpeg.martin-riedl.de/download/macos/arm64/1787073674_9.0.1`
(`ffmpeg.zip` / `ffprobe.zip`); Linux and Windows CI use BtbN's n9.1 gpl
builds. Put that `ffmpeg` first on `PATH`, `brew shellenv` otherwise wins.

`POSTKIT_IAB_VALIDATION_STREAMS` names a directory holding DTS's 148 IAB
validation streams and their reference verdicts, which
`scripts/fetch-iab-validation-streams.sh <directory>` downloads. The `iab` test
that checks all 148 fails when it is unset.

`POSTKIT_DECODE_MEASURE_CLIP`, `POSTKIT_DECODE_MEASURE_FILTERS` and
`POSTKIT_DECODE_MEASURE_SIZE` drive the ignored throughput test in
`ffmpeg_decode`.

grok's accelerator plugin runs the wavelet and T1 on a device. grok looks for
`libgrokj2k_plugin` under `GRK_PLUGIN_PATH`, then in the working directory, then
next to the executable, and searches nowhere at all when `GRK_NO_PLUGIN` is set,
which keeps everything on the CPU. Call `grok_encoder::use_gpu` after
`grok_encoder::initialize` and every encode and decode in the process runs on
the device, `grok_encoder::use_cpu` sends them back. A reduced decode and a
tiled stream stay on the CPU either way. An encode then runs as one batch
through the plugin's pipeline: the encoder threads submit their frames and the
writer collects the code streams the plugin hands back on its own threads, so
the pipeline stays full instead of taking one frame at a time. The frame shape
comes from the first frame, and a shape or a set of parameters the plugin
declines puts the whole run back on the CPU. A decode still routes per call,
and an encode with a PSNR target stays on the CPU, because a frame over the
byte cap is compressed again by rate. `EncodeRunOptions::encode_threads`,
`StreamEncodeOptions::encode_threads` and `CompressParams::encode_threads` set
how many encoder threads the pipeline runs, and the `encode_threads` argument of
`grok_encoder::use_gpu_with_authentication` sets how many host threads the
plugin runs, 0 meaning one per CPU the process may run on. A grok whose
`grk_plugin_init_info` has no `num_threads` field ignores the plugin count.

The player is the exception to per-call decode routing: `grok_player` runs its
full-resolution decodes as one in-memory batch, the plugin's threads pull
codestreams from the player's queue, and a DCP batch comes back as 8-bit sRGB
transformed and packed on the device. An App 2E batch comes back the same way,
through the transfer table and gamut matrix the player hands the plugin, so the
host tone maps no played frame either. A reduced decode stays on the CPU. One
process shares one device through `device_lease::DEVICE_LEASE`: an encode waits
for the player to end its batch, and the player stays on the CPU while an encode
holds or waits for the device. The player prints
`grok player decode backend: device, colour on the device` (or `cpu`) on stderr
when a batch begins. A 4096x1716 DCP sustains 32.7 frames a second on an RTX
3060 laptop after a 1.35 s batch start, against 20.5 on the 16-worker CPU pool.
A 4096x2160 12-bit App 2E IMP sustains 21.0 frames a second with its transform
on the device, against 11.8 with the host running it.

With the plugin on, the decode runs on CUDA on Linux/Windows and on
VideoToolbox on macOS. Frames reach the batch in the layout the
plugin takes (planar YUV when it can) rather than the one postkit converts
itself. A yuv420p, yuv422p, yuv420p10le or yuv422p10le source goes to the encoder
as its own three planes and the device upsamples the chroma, converts YUV to
RGB and runs the X'Y'Z' transform. Every other source goes as packed 16-bit
RGB, little-endian when the plugin takes the interleaved buffer as it comes off
the decode and big-endian when postkit deinterleaves it into grok's component
buffers. postkit asks the plugin which of those it takes before starting the
decoder, since the answer decides what the decode hands over. A subtitle burn,
postkit's own P3 or Rec.2020 transform, the HDR-to-DCI LUT, a filter that
changes the pixel format or the colour, and a PSNR target each keep a run on
packed RGB. An 8-bit YUV source on packed RGB decodes through `format=gbrp16le`
first, because swscale converts 8-bit YUV straight to rgb48 at 8 bits and lands
about two codes of 255 off the exact colour.

A crop, a scale or a pad runs on whatever the decode hands over, so on planar
YUV it runs on the source's own planes: 6.3 CPU seconds over the bare decode
on 1442 frames of 2048x872 yuv420p, against 73.0 for the same plan converted to
16-bit RGB first.

`cargo test --features grok-gpu` runs the device round trip and needs a machine
with the plugin, CI has no GPU: `tests/grok_gpu.rs` for the round trip,
`tests/grok_gpu_yuv.rs` for the planar YUV source and
`tests/grok_gpu_rgb48le.rs` for the interleaved one. This needs grok v20.4.3 or
newer, which has `grk_plugin_set_enabled`, and the player's App 2E device
transform needs v20.4.6, which adds
`grk_plugin_batch_decompress_memory_info::display_transform`. A plugin built with licence checking
takes the licence from `POSTKIT_GPU_LICENSE` and the registration server from
`POSTKIT_GPU_REGISTRATION_URL`, through `grok_encoder::use_gpu_from_environment`.

`POSTKIT_RENDER_TIMING` set to anything makes the grok player print one line to
stderr every 96 uploaded frames, `grok player render:` and the mean, median and
max milliseconds of the texture upload and of the whole `render_opengl` call.

## Usage

Add to your `Cargo.toml`:

```toml
[dependencies]
postkit = { git = "https://github.com/PostPerfection/postkit.git", tag = "v0.5.0" }
```

## License

AGPL-3.0-or-later. Copyright (C) 2026 Grok Image Compression Inc. See [LICENSE](LICENSE).

The IAB renderer's Cartesian extent panner and side wall row exclusion in `src/iab/panner.rs`
follow EBU's [ear](https://github.com/ebu/ebu_adm_renderer) 2.1.0, under the BSD-3-Clause-Clear
licence in [src/iab/LICENSE-ear](src/iab/LICENSE-ear).
