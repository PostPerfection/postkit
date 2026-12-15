# Planned

- Follow-ups to the in-process decode (decided 2026-10-01).
  - Every package bundles the FFmpeg libraries from the
    PostPerfection/ffmpeg-mpv-builds release the build linked.
  - A device denoiser of our own, written from scratch. `atadenoise` and
    `hqdn3d` both run about 28 fps on 4K on hercules, so a denoised encode
    stays CPU bound.
  - Padding on the device, as a measured optimisation. The pad filter runs in
    the in-process graph.

- Remove libmpv from ffmpeg-mpv-builds (2026-12-14). No app links it, but
  ffmpeg-mpv-builds v2.0.0 still builds mpv, libplacebo, LuaJIT and
  libdisplay-info, so every package still carries libmpv and requires libass.
  The apps' release workflows check for libass and their READMEs list libmpv
  in the packages until a v3.0.0 without them is pinned. setup-libmpv is
  archived afterwards.

- Extract the wizards' progress event into postkit (2026-08-17, proposed, not
  accepted). Both wizards emit the same `PipelineProgress` from their src-tauri
  glue: job_id, stage, message, frame, total_frames, fps, elapsed_secs, percent.
  Same shape as the job_queue move: the event type defaults into postkit,
  the wizards keep the tauri emit calls.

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
