# Planned

- Follow-ups to the in-process decode (decided 2026-10-01).
  - Every package bundles the FFmpeg and libmpv libraries from the
    PostPerfection/ffmpeg-mpv-builds release the build linked, the deb and rpm
    drop the distro libmpv dependency, and setup-libmpv is archived afterwards.
  - A device denoiser of our own, written from scratch. `atadenoise` and
    `hqdn3d` both run about 28 fps on 4K on hercules, so a denoised encode
    stays CPU bound.
  - Padding on the device, as a measured optimisation. The pad filter runs in
    the in-process graph.

- The mpv level meter reads 0.3 to 0.6 s ahead of what is heard. The `astats`
  filter sees each block when mpv decodes it, before the audio output buffer,
  and `af-metadata` carries no timestamp to hold a reading back by. The grok
  player's meter is placed at the played position.

- Stereoscopic JPEG 2000 stays on libmpv. `GrokPlayer::accepts` returns false for
  `EssenceType::Jpeg2000Stereo` and `load` refuses it by name, because the mono
  AS-DCP reader cannot read it. Needs asdcplib's stereo reader.
- Remove libmpv once g2g covers what it still does (2026-12-14). In guikit the
  OpenGL setup (`init_opengl`, `is_initialized`) goes through the mpv core, a
  load stops mpv first, the preview glue still calls `player.mpv()` for
  `forget_loaded_file`, metadata, overlays and picture filters, the mpv choice of
  `g2g_chosen` keeps a libmpv path, and `render_software` errors on g2g, which
  glass2glass's design TODO lists as the g2g-player software render.
  Stereoscopic JPEG 2000 plays on mpv (item above). Timelines without JPEG 2000
  already play on g2g through `edl://`. In postkit `mpv_render` with the level
  meter and OSD overlay, `composited_preview` and `timeline` call libmpv, and
  g2g-player has its own level meter and overlays. After the move the `libmpv`
  feature goes, ffmpeg-mpv-builds drops mpv, libplacebo, LuaJIT and
  libdisplay-info and keeps FFmpeg for g2g-player, and the level meter,
  non-blocking render and embedded playback hand pass items close with it.
- Verify the non-blocking render live (2026-08-17). `render_opengl` now passes
  `MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME = 0` with `video-timing-offset` 0,
  because the default wait parked the app's main thread for most of each frame
  period and the whole wizard UI starved during playback (frozen play icon,
  playhead and timecode until paused). Headless GL probes pass; what remains is
  a hand pass in a wizard: transport controls track live during playback, A/V
  sync and smoothness are unchanged.

- Extract the wizards' progress event into postkit (2026-08-17, proposed, not
  accepted). Both wizards emit the same `PipelineProgress` from their src-tauri
  glue: job_id, stage, message, frame, total_frames, fps, elapsed_secs, percent.
  Same shape as the job_queue move: the event type defaults into postkit,
  the wizards keep the tauri emit calls.

- Embedded playback hand pass. The libmpv render engine (src/mpv_render, libmpv
  feature) and the three guikit hosts are in both wizards and CI compiles all
  three platforms, but neither the macos nor the windows host has run on real
  hardware. Untested by hand on linux too: closing the preview panel (the GL
  area shrinks to 1x1 and the render loop must keep answering), and no
  automated orientation check exists because framebuffer readback returns
  black, so eyeball after any render change. Off linux nothing about linking
  (mpv.lib or libmpv.dll.a in MPV_LIB_DIR on windows, homebrew's mpv.pc on
  macos) or running is verified.
- Player controls the wizards lack, easyDCP Player parity: loop (dom#2700),
  markers (dom#2893), waveform (dom#3091), 3D view modes
  (dom#1974, dom#3165), A/V sync offset (dom#3083). They waited on real-time 4K
  decode, which the device backend now gives.
- SDI output via Blackmagic DeckLink (easyDCP Player+ parity) for reference
  monitoring. The board is driven by glass2glass DeckLink sink elements, built on
  the DeckLink SDK through a C shim, which schedule frames and embedded PCM on the
  board clock. The player feeds them the decoded, colour-managed frames of the
  preview and the PCM of the sound MXF. Needs the physical board to verify.
- SDI capture from a DeckLink input (Clipster 7 parity, surveyed 2026-10-17 in
  dcpwizard's DESIGN_TODO). A glass2glass DeckLink source on the same shim,
  recording to a frame folder and WAV the wizards already take. Needs the board.
- Warn on a source whose B-frames carry no reorder. A raw HEVC stream has no
  timestamps, so `ffmpeg -c copy` into MP4 writes pts equal to dts, two frames
  back, hides the first two behind an edit list and presents the rest out of
  order (postkit's own Dolby Vision fixture did this until b458c46, an x265 base
  layer with dovi_tool RPUs remuxed the same way still does). `probe_video` reads
  the file as ffprobe does, so nothing refuses or warns. Check the first packets
  for pts equal to dts on a stream whose SPS allows reordering and refuse or warn
  by name. Which remux recipe repairs such a file is not known yet.
- DTS:X. Would ride the generic DCData (ST 429-14) aux path, but the correct
  DataEssenceCoding UL could not be confirmed from asdcplib sources or SMPTE docs, so
  no `wrap_dcdata` was added rather than emit a wrong UL. Revisit once a confirmed UL
  exists.
- P-HFR gets no separate bitrate limit. `DCI_MAX_BITRATE_MBPS` is the flat DCI
  figure, which is the only one with normative text behind it: DCSS 4.3.3 states
  byte caps per frame and every one works out to 250 Mb/s. Two other numbers are
  in circulation for high frame rates and neither is normative. ISDCF's P-HFR
  paper (v005, 2012) sets 500 Mb/s for the total codestream of 2K stereoscopic
  HFR, keyed on a P-HFR-2K picture essence label, and calls itself a proposal for
  experimental use. asdcplib applies 400 to that same label with no source cited,
  which is stricter than the document defining the label. Applying either would
  mean reading the essence coding UL, which nothing here does. Settle which
  number is right before adding that.
