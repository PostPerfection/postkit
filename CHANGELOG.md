# Changelog

## Unreleased

### Added
- **Lossless IMF pictures**: `j2k::imf_reversible_rsiz` gives the reversible IMF Rsiz of a raster, and an encode or a held still under one is lossless. `EncodingProfile.lossless` is set for the archival preset.
- **Picture frames of any size are read**: `j2k::codestream_read_buffer` sizes the buffer from the picture. The preview, the player, `restore_package` and `unwrap_picture_mxf` stopped at 8 MiB, and a lossless UHD frame can be 40 MB.
- **excalibur as the JPEG 2000 codec**: the `excalibur` feature encodes and decodes with excalibur in place of `grok-ffi`, and only one of the two can be on. The pipeline's encodes and the player's full resolution decodes run on its GPU plugin, `libgpup.so`. `jpeg2000` is the feature both codecs turn on.
- **`device_decode::DecodeBatch`**: decodes a run of codestreams in one GPU batch into `xyz12le` pictures. A frame the device does not decode is handed back, and `begin` returns `None` while an encode has the device.
- **Scope screen placement for the grok player**: `PresentationSettings.screen` is a `ScreenShape`. `ScreenShape::Scope` places the picture in a centred 2.39:1 band of the output, as a constant height scope screen shows it, and leaves the rest black. A flat picture is pillarboxed in the band and Fill crops to the band. `ScreenShape::Output`, the default, uses the whole output as before.
- **`colour::XyzToRec709`**: 12-bit DCI X'Y'Z' codes to 16-bit Rec.709 with the 52.37/48 scale, the inverse of `DcdmTransform::to_xyz` for `Rec709` (gamma 2.2) or `Rec1886` (gamma 2.4), and `new` refuses any other space. `frame_xyz12le_to_rgb48le_inplace` converts an ffmpeg `xyz12le` frame in place. A colour encoded and converted back is within 0.001 in linear light at either gamma.

### Changed
- **Picture plans take the source's pixel shape**: `PictureProcessing::plan`, `plan_with_transparent_pad` and `fill_crop` take a `SourceRaster` of width, height and `PixelAspect`, and the fit sizes the picture by the width it is shown at, so a 720x576 16:9 PAL source fits a Flat box as 1920x1080 where it fitted as 1350x1080. `VideoInfo` has `pixel_aspect`, read from ffprobe's `sample_aspect_ratio`, and `VideoInfo::raster` returns the `SourceRaster`. `encode::source_raster` returns a `SourceRaster`, and the in-process decode's probe reads the same aspect. `PicturePlan.rotated_width` and `rotated_height` are `rotated`, a `SourceRaster`. `probe::parse_pixel_aspect` reads ffprobe's `64:45` spelling.
- **The compressor's X'Y'Z' transform takes a gamma**: `CompressParams.apply_xyz_transform` and `StillHold.apply_xyz_transform` are `xyz_source_gamma: Option<f32>`, passed to grok's `xyz_source_gamma`, and `SourceColour::applies_xyz_transform` is `compressor_xyz_source_gamma`. `ColourSpace::Rec1886` (`rec1886`, `bt1886`) is Rec.709 with gamma 2.4, and `SourceColour::DisplayRgbBt1886` sends it through grok's transform. `SourceColour::is_display_rgb` is true for the three display RGB variants. A flat 50% grey compressed losslessly and decoded lands within one code of the computed Y' at both 2.2 and 2.4. Needs a grok with `xyz_source_gamma`.
- **libmpv is gone**: the `libmpv` feature, `mpv_render` with `MpvRenderPlayer`, its level meter and OSD overlays, and `build.rs`'s libmpv link go, and so does `mpv::MpvPlayer`, the mpv IPC player. `package_source`, `pick_picture_mxf` and `find_mxf_files` move from `mpv` into `composition_timeline`, `composition_timeline::mpv_source` is `edl_source`, `timeline::mpv_edl_uri` is `timeline_edl_uri` and `composited_preview::render_mpv_preview_stretches` is `render_edl_preview_stretches`. g2g-player plays the `edl://` sources.
- **FFmpeg 9.1 with the deckard-ffmpeg library patches**: CI links ffmpeg-mpv-builds v2.0.0, which builds FFmpeg release/9.1 with the AVX2 swscale and ProRes kernels, faster mov and matroska index loading, and libdav1d frame skipping from deckard-ffmpeg. `ffmpeg-next` is 9.1, and the libraries are libavcodec 63.
- **Overlapping subtitles get their own hint**: `subtitle_hints` says when a subtitle starts before the one before it ends, so both draw over each other unless they are placed apart. The two-frame gap hint no longer fires on an overlap.
- **Subtitle parsers raise on what they cannot read**: `subtitle_retime::parse_srt` returns a `Result` and names the line of a malformed cue. It reads hours left out, `.` before the milliseconds, trailing coordinates and a counter line that is not a number. A malformed ASS line raises too, and tags with no meaning in `StyledCue` are listed in `warnings`. `ParsedCues` replaces `AssParsed`, and `parse_mks` returns it. `StyledRun` no longer implements `Eq`.
- **Timeline subtitles are joined as ASS**: `timeline::join_subtitles` loads every clip format through `load_styled_cues` and writes `JOINED_SUBTITLE_FILE`, now `timeline_subtitles.ass`, so the clips' styling and placement carry through.
- **PAC vertical position is measured from the anchored edge**: a bottom-anchored PAC row gives its distance from the bottom, as for every other format.
- **Grok 21.2**: postkit builds against grok v21.2.0 and no longer sets `rate_control_algorithm`, which grok 21.1 removed. Rate control runs PCRD, as before.
- **The watch folder runs `create` for both wizards**: `watch_directory` takes a `WatchCommand` and a closure giving each master's `PackageTarget`, runs the calling binary's `create` with the master's wav and subtitle sidecars, writes its output to the job log, moves the sidecars and then the master into `done/` or `failed/`, and posts the `created` or `failed` webhook. A master in `done/` or `failed/` now has its sidecars there already. A missing watch folder is an error. `job_log::job_log_path` and `fs::unused_path` are new, and `kdm_store` names a clashing KDM through `unused_path`.
- **A GPU plugin that cannot start names its cause**: `use_gpu_with_authentication` turns the plugin's numbered init failure into a sentence, such as a rejected licence, a licence in use on another machine or an unreachable licence server.
- **A video's mono tracks join into one sound**: new `embedded_sound` picks the sound inside a video. Several audio tracks that are all mono join in track order, so six mono tracks give one 6-channel sound. Anything else gives the one track ffmpeg takes with no map, a default track first, then the widest. The timeline's clip sound uses it, where it took the first audio track.
- **A timeline preview render never waits for a build on the accelerator**: both preview renders compress with grok's `cpu_only` set, new in grok 20.4.18, so neither begins a plugin batch or takes `DEVICE_LEASE`, and grok compresses each frame on the CPU while the plugin is on for the process. `CompressParams` gains `cpu_only`. A cinema codestream under the 16384 byte minimum is still decoded once on the device before it is padded with noise, since grok has no per-decompress flag.
- **The timeline preview renders the stretches mpv and the grok player cannot play from the sources**: `composited_preview::render_mpv_preview_stretches` and `render_grok_preview_stretches` take a timeline, its `EncodeRunOptions`, a cache directory, a cancel flag and a callback of `PreviewRenderProgress`, frames rendered over the frames this call renders. Every stretch with a clip above layer 0, or a layer 0 still or image sequence, goes through the build's compositor, into an MJPEG `.mkv` at `-q:v 2` in `yuvj444p` with BT.601 full range for mpv, or into a directory of codestreams at the build's compression for the grok player. The BT.601 matrix is the one mpv and ffmpeg decode every JPEG with, whatever colour space the container names. A timeline the build refuses is refused with the build's message. A fit wider than 2048 renders at half its box, raster and offsets, by `preview_fit`, and the crop stays in source pixels. Subtitle burns are left out. Each render is named by a SHA-256 of what its pixels depend on: each clip's file size and modification time, its frames in the stretch, layer, opacity, picture processing and source colour, the frame rate, the black raster, the compression for codestreams and a format version. A second render of an unchanged stretch reuses the file. A render writes into a partial directory and is moved into place when it finishes, and each call deletes the renders in the cache directory the timeline no longer uses. Both return `timeline::RenderedStretch`es, and `mpv_edl_uri` takes them and plays each in place of the layer 0 clips and gaps under it. `timeline::played_stretches` gives the same cut for the grok player, and `preview_renders_any_stretch` says whether a timeline has anything to render.
- **A bottom picture with alpha goes over black**: a single source, a timeline layer 0 clip or the base of a composite stretch whose pixel format has alpha decodes through `format=gbrap16le,premultiply=inplace=1`, which multiplies each colour sample by its alpha. The alpha used to be dropped, so a transparent pixel encoded the colour under it. `still::build_still_frames` takes the same filter, and `grok::load_tiff` multiplies a TIFF with four samples a pixel by the fourth. `dolby_vision::convert_hdr` to SDR and the new `colour::convert_colour_over_black` put the filter ahead of their own, for an intermediate an encode reads next. `encode::SIXTEEN_BIT_OVER_BLACK_FILTER` and `PixelFormatInfo::has_alpha` are public. A picture with no alpha decodes as before.
- **A timeline clip whose picture is an image file holds that image**: a directory is still an image sequence. A still's in point is 0 and its out point is the hold, and `Timeline::check` refuses another in point by name. `timeline::probe_source` is public and returns `SourceLength::Still` or `SourceLength::Counted` with the frames and rate. A one-clip still timeline sets `SingleClipBuild::still_hold_frames`. A layer 0 still with nothing over it is encoded once, or once per change of burnt-in cues, and its codestream is hard-linked for every frame of the hold and written once a frame into a stretch's track file. A still on any layer of a composite is decoded once and reused for every frame. With `detect_picture_findings` on, a layer 0 still that blackdetect finds black over its hold reports one black run over the whole hold, from `picture_findings::detect_black_in_held_image`, and never a frozen one.
- **Timeline files are version 2, and a clip has a start frame, a layer and an opacity**: `Clip` gains `start`, the timeline frame its in point lands on, `layer`, 0 by default, where a higher layer lies over the lower ones, and `opacity`, 0 to 1 and 1 by default. `Timeline::read` refuses version 1. Clips on one layer cannot overlap, only layer 0 clips carry sound, and `total_frames` is the furthest clip end on any layer. Layer 0 may leave gaps: `render_sound` writes silence there, `render_black` writes one black ffv1 clip as long as the longest gap, and `mpv_edl_uri` takes it to fill the gaps in the preview, which plays layer 0 only.
- **The grok player plays a timeline's rendered sound and its subtitles**: `SourceOptions` gains `sound`, a `SoundFile` WAV with the frame rate it is cut at and the WAV frame under the range's in frame, which replaces the source's own sound. The feeder reads a 16, 24 or 32-bit integer WAV an edit unit at a time, edit unit n starting on sample frame floor(n * sample rate / fps), so queued clips that each start where the previous one ended play the WAV end to end across the hand-off, with the sound delay and output layout applied as for MXF sound. `subtitles` is a `SourceSubtitles`: `Composition`, the default and the behaviour before, `Empty`, which clears both slots while the source plays, or `File`, a `SubtitleFile` in the subtitle slot whose cue times plus `source_frame_at_time_zero` frames are source times, so a clip's own file plays with 0 and a timeline-wide file with the clip's in frame less its timeline start. A cue ending before the source's first frame is dropped. `codestream_fps` gives a directory of bare codestreams the rate to play at in place of 24.
- **`ImfCpl` writes segments of sequences that play ordered windows of track files**: `ImfCpl::resources` is replaced by `segments`, each an `ImfSegment` of `ImfSequence`s, and each sequence carries its kind, its `track_id` and an ordered list of `ImfResource`s. `ImfResource` loses `kind` and gains `entry_point` and `source_duration` beside `duration`, which stays the IntrinsicDuration. A virtual track that runs through several segments keeps one TrackId, the one its sequences share, and every Segment, Sequence and Resource Id is fresh. EntryPoint is written when it is not 0, between IntrinsicDuration and SourceDuration. `ImfSequence::whole_track_file` is the one-resource virtual track every caller wrote before, and a CPL of one segment of those writes the same XML as before.
- **Both preview players draw deep colour into a framebuffer of 10 bits or more**: `GrokPlayer::init_opengl` and `render_opengl` and `MpvRenderPlayer::render_opengl` take `deep_colour`, the host's measured framebuffer depth. With it on, the grok player's CPU pool colours a DCP frame to 16 bits, `XyzToSrgb::frame_xyz12le_to_srgb16` or `XyzToIcc::frame_xyz12le_to_rgb16`, whose top byte is within one code of the 8-bit result, and uploads it as `GL_RGBA16`. Subtitles, overlays, the stereo packing and the software presenter take either depth, and a session can mix them. mpv gets `MPV_RENDER_PARAM_DEPTH` 10, the depth it dithers to, since its GL backend ignores `internal_format`. A frame the device colours to 8 bits, an IMF frame and a plain RGB frame stay 8 bit, and so does every frame on Linux, where the GTK GL area is an 8 bit surface.
- **The grok player shows an IMF composition's IMSC subtitles, text and image**: each SubtitlesSequence resource is read from its AS-02 timed text MXF and placed on the composition clock from its Segment's start, after the resources before it in the sequence. `subtitle_formats::imsc::parse_imsc` reads IMSC 1.x text with its timing, italic, weight, underline, colour, alignment and region placement. It takes an image resolver, as `parse_dcp_subtitle` does, and turns a div or p carrying `smpte:backgroundImage` into an image cue stretched over its region, the region's origin and extent read against the root `tts:extent`, so a 3840 px wide region on a 1920 px frame draws at half size. The player reads the track file's PNG resources and finds one by a `urn:uuid:` reference or by a file name, through the type 5 UUID of the name that ST 2067-2 5.4.5 and asdcplib's as-02-wrap give the resource. A reference the track file does not carry gives no cue and a player warning naming it, one for each document. `tts:luminanceGain` is ignored. `StyledCue` gains `image_area`, a `FrameArea` in percent of the frame the raster stretches the image over in place of the alignment, and `ImscDocument` carries `unresolved_images`. Sequences of one language share a slot. `SubtitleSegment` takes `reels` and `offset_seconds` in place of `reel`, and `Composition` loses `unread_subtitles`.
- **FFmpeg linking is behind the `ffmpeg` feature, on by default**: without it postkit pulls in neither ffmpeg-next nor ffmpeg-sys-next and builds with no FFmpeg libraries installed. The in-process decode goes with it: `encode::stream_encode_inprocess`, `stream_encode_inprocess_with_mxf_feed`, `grok_encoder::encode_video_pipeline` and its resumable forms, and the `pipeline` and `planar_rgb_filter` modules. Postkit CI runs clippy with `--no-default-features`.
- **`save_cinema` matches a stored cinema by facility id first**: a cinema whose FLM renames it is updated in place, keeping its id, screens and bookings, and its deliveries take the new name so a resend still finds it. `CinemaSaveReport` gains `renamed_from` with the old name. A rename to the name of another stored cinema is refused.
- **A KDM's signature is checked before its keys are decrypted**: `unwrap_kdm`, `unwrap_kdm_file`, `ContentKeys::from_kdm` and `rewrap_dkdm` verify the KDM's enveloped XML signature against the certificate it embeds and refuse a KDM with `KDM carries no signature` or `KDM signature is invalid: ...`, so a KDM edited after signing no longer unwraps or re-wraps. `parse_kdm` still reads an unsigned KDM.
- **A fit takes a scale and an offset**: `Fit` gains `placement`, a `Placement` of `scale_percent` and `offset_x`, `offset_y` in raster pixels, defaulting to 100, 0 and 0, which plans the filters it did before. The scale multiplies the fitted size and may grow the picture past the box and the raster. On each axis a picture that fits the raster is padded at the centre plus the offset, held inside the raster, and one that overflows it is cut by a `crop` after the `scale` to a raster-sized window that starts at the centred overflow minus the offset, held inside the picture. `PicturePlan` gains `placement`, `overfill_left`, `overfill_top`, `visible_width` and `visible_height`, and `describe()` names a scale other than 100, the cut and the offset. A scale that is not a positive number fails the plan. `Fit`, `PictureProcessing` and `PicturePlan` are no longer `Eq`.
- **Both preview players meter the sound they play**: `GrokPlayer::set_level_meter` and `MpvRenderPlayer::set_level_meter` turn a level meter on and off, off by default, and `audio_levels` returns each source channel before any downmix or routing as an `audio_levels::ChannelLevel` with its `label`, the `peak_dbfs` since the previous read and the `rms_dbfs` over the last 300 ms, or `None` while the meter is off or nothing with sound is loaded. Silence and a paused player read `SILENCE_FLOOR_DBFS`, -100. The grok player's sound feeder measures each edit unit it reads and places it where the device will play it, so a read returns what the device has played to, not the half second the feeder reads ahead. A channel is named by its MCA tag symbol without the `ch`, by the SMPTE 429-2 order (L, R, C, LFE, Ls, Rs, Lrs, Rrs) when the MXF has no labels, and `Ch N` otherwise. mpv gets an `astats` filter behind `asetnsamples` in its audio chain only while the meter is on, read through `af-metadata`, with channels named by mpv's speakers (FL, FR, FC, LFE and so on). Its readings run 0.3 to 0.6 s ahead of what is heard, because the filter sits before mpv's audio output buffer, and an audio-only file's position moves in 0.3 s steps while the meter is on.
- **The grok player shows a CPL's subtitles and closed captions**: loading or queueing a composition fills the two subtitle slots with its MainSubtitle and ClosedCaption (or Interop MainClosedCaption) tracks, from the composition's own package or the other packages, on the composition clock: each reel's cues move by the reel's start and its entry point and stop at the reel's end, so ranges and the gapless hand-off keep them right. A SMPTE ST 429-5 timed text MXF is read through asdcplib, decrypted with the content keys when encrypted and refused by name without them, and its PNG resources are drawn as image cues. An Interop subtitle XML has its PNGs read beside it. `subtitle_formats::dcp::parse_dcp_subtitle` reads Interop DCSubtitle and SMPTE ST 428-7 SubtitleReel text and image cues with their italic, weight, underline, colour and placement. A reel carrying a track in several languages gives the slot one track a language: `GrokPlayer::set_subtitle_language` picks one, and later compositions keep it when they have it. `metadata_json` gains `subtitle_track` and `caption_track`, null or the shown language, every language and the visibility. `composition_timeline::Composition` gains `subtitles` and `captions`. Fonts a timed text MXF carries are not used.
- **Interop PNG subtitle times count 4 ms units**: `subtitle_formats::interop::parse_interop_png` read the last field of TimeIn and TimeOut as frames at a frame rate, where Interop counts editable units of 4 ms, so `00:00:05:125` is 5.5 s. It takes no frame rate any more.
- **IMPs list in `package_library` and play with sound on the grok player**: `read_package` reads an IMF CPL (ST 2067-3) as `Standard::Imf`, with its ContentTitle, composition EditRate and the MainImageSequence duration, and `CompositionEntry` gains `imf_picture`: the CPL's ApplicationIdentification and the colour primaries and transfer characteristic the picture's essence descriptor signals. Only the track file says an IMF picture is encrypted, so the first picture track the package holds has its header read, and an AS-DCP track file named by an IMF CPL makes the package unreadable. `composition_timeline` resolves an IMF CPL's sound from the resources of its first MainAudioSequence track, through the other packages too, and `SoundSegment` gains the resource `edit_rate`. The player reads AS-02 PCM, clip-wrapped, in edit units of that rate, so 48 kHz at 24000/1001 gives 2002 sample frames a frame. asdcplib's AS-02 PCM reader cannot decrypt, so encrypted AS-02 sound refuses the load by name. `preview_colour::transfer_of_label` and `primaries_of_label` map a colour UL for both.
- **The grok player reports how fast it could decode**: `metadata_json` gains `decode_capacity_fps`, the frames a second the decode pool could produce at the current scale, colour and stereo output, where `decoder_fps` is the presented rate and stops at the container rate. On the CPU pool it is the worker count over the mean time a worker spent on each of the last 32 frames, both eyes of a stereo frame counted. On the device it is the mean gap between frames coming back while the device had more frames to pull. It reads null until one decode per worker is timed, and again after a load, a seek, a queue hand-off, or a change of scale, profile or stereo output. On this laptop it reads within about 10 percent of what the pool sustains on the CPU at 2K and 4K, and on the device at 2K and side by side at 4K. On the device at 4K mono it reads about 40 percent high. The pool bench prints the reading next to the sustained rate and the rate up to 90 percent of its frames, which leaves out the frames a device batch holds back until it drains.
- **`kdm_distribution` holds the KDM manager's logic**: the cinema and screen model, FLM import, email, batch issue, formulation resolution and the JSONL history moved here from dcpwizard-core. `flm::parse_flm` reads SMPTE ST 430-16:2017 Extended FLMs, with facility id, IANA time zone, contacts, address, KDM delivery emails and each suite's SM device and authorized devices with their certificate chains put leaf first, and still reads the ST 430-7 shape. `screen_checks` runs ISDCF Doc 5 Annex A on a screen before a KDM is written and names the screen, the certificate and the rule of every failure. `formulation::choose_formulation` picks a formulation per screen from its devices. `issue::issue_from_dkdm` re-wraps a DKDM to many screens with windows written as 25 character RFC 3339 times in each cinema's zone, a fresh IssueDate, and one ZIP per cinema named by the 2009 KDM Naming Convention. `email::send_bundle` mails a ZIP with its name as the subject. `database::DistributionDatabase` keeps cinemas, screens, certificates, titles, bookings and issues in sqlite, imports the dcpwizard JSON cinema database and JSONL history, and `issue_booking` issues a booking's screens and records each KDM. `plan_booking` returns each screen's window, formulation, warnings and refusals without writing anything, and `deliver_bundles` mails each cinema's ZIP and records the SMTP result in a `deliveries` table, which schema version 2 adds. Each ZIP is written with its KDMs beside it in a folder of the same name. `screen_checks::check_screen_certificates` checks a screen's chains at one time with no window, and `window::check_time_zone` and `time_zone_names` give the IANA zones. Name fields are transliterated to ASCII, so Café becomes Cafe. `update_booking` changes a booking's screens, window and formulation, and `remove_booking` deletes a booking while its issues and deliveries stay. Each booking screen records whether it was `issued` and whether it `needs_reissue`, which a new window or formulation sets on the issued screens and the next issue to the screen clears, and `Booking.pending_screen_ids` lists the screens with no KDM or a stale one. Schema version 4 adds both columns to `booking_screens`. `issue_booking` and `plan_booking` take an `IssueScope` of `AllScreens` or `PendingScreens`. `plan_cinema_pending` and `issue_cinema_pending` plan and issue every booking's pending screens at one cinema, one ZIP per booking. `issue_cinema_pending` issues each booking on its own and reports a booking that fails with its error while the rest still issue. `save_cinema` matches a cinema and its screens by name and returns a `CinemaSaveReport` with the screens added, removed or with a changed recipient or authorized device certificate, and the bookings holding a KDM for a changed screen, whose screens it marks `needs_reissue`. A delivery reads back as a `StoredDelivery` with its `id`, `DeliveryRecord` gains `content_title`, the {title} of the email, and `resend_delivery` mails a delivery's ZIP again to the cinema's addresses as they are now and records a new delivery with the SMTP result. `expiry::expiry_report` lists, for every booking that has not ended, the DKDM's not valid after and each booked screen's recipient and authorized device certificates that expire before the booking ends at that cinema, every signer chain certificate with the bookings that end after it, and the bookings at a cinema whose time zone cannot place the end in UTC.
- **Certificate chains are checked against ST 430-2 rules 1 to 18**: `check_chain` reports each failure with its rule number, and `validate_chain` and the KDM signer check go through it, so a signer chain without an AuthorityKeyIdentifier, dnQualifier or path length constraint, as postkit generated before 2026-08-15, can no longer sign a KDM. `generate_certificate` caps a child's expiry at its issuer's. `KdmConfig` and `RewrapConfig` take an `issue_date`, a re-wrapped DCI KDM keeps the DKDM's ContentAuthenticator, which names the CPL signer, and a duration end keeps the start's UTC offset instead of being labelled +00:00. `parse_duration` and `resolve_kdm_window` are public.
- **A monitor ICC profile colours DCP frames on the device**: with a profile set, a DCP device batch hands the plugin a display transform. Its `transfer` is the DCI 2.6 decode table, its `matrix` the profile matrix with the 52.37 over 48 scale and the D65 to D50 adaptation folded in, and its `output_thresholds` the light at which each 8-bit code starts on each channel, read off the CPU path's own output tables, so the device picks the code the CPU picks. This replaces handing planes back for the CPU to colour. On this laptop's RTX 3060 a 4K DCP plays 35.5 to 38.1 fps with a Display P3 profile, against 34.9 to 35.1 with none and 16.9 to 18.3 through the CPU colouring. Inside flat colour patches the device frame matches the CPU frame on all but 4 of 14.2 million samples, which differ by one code. `build.rs` reads `grk_plugin_display_transform` in the grok.h pkg-config finds and sets `cfg(grok_display_output_thresholds)` when it has `output_thresholds`. Against grok without the field, v20.4.15 and older, a profile keeps the CPU colouring. A profile change during a batch ends it and begins one with the new tables.
- **The grok player logs where its sound starts**: on load, seek and the queue hand-off the sound feeder prints `[preview] sound: starts at composition frame N, sample S of R Hz`, or `the queued composition follows on at ...`, with the frame counted from the composition's first frame, so a ranged row's sound start reads off the log.
- **The grok player plays stereoscopic DCPs**: `GrokPlayer::accepts` takes DCI 3D picture tracks, and `set_stereo_output` picks what a 3D source shows: `StereoOutput::LeftEye`, the default, `RightEye`, `SideBySide` with each eye squeezed to half the width and the left eye on the left, or `TopAndBottom` with each eye squeezed to half the height and the left eye on top. A change while playing behaves like a decode scale change, and a mono source ignores the setting. A single-eye output decodes one eye, so it costs what a mono picture does. Side by side and top and bottom decode each eye as its own job on the CPU pool or the device and pack the pair once both are in. On this laptop a synthetic 2K frame sustains 24 fps on the CPU pool with both eyes against 53 mono, and 49 fps on the RTX 3060 against 73 mono. Subtitles and overlays are drawn into each eye, the masks cover each eye's edges in the GL and software presenters, and ranges, the queue hand-off, ICC, brightness and scaling work as for mono. `metadata_json` gains `stereoscopic`. `preview::resolve_picture` opens a 3D track and the still path reads its left eye. Frame sequential output is not offered: the host GL area draws when it is asked to and reports no flip timing, so the player cannot tell which eye is on screen.
- **The grok player plays a frame range of a composition**: `GrokPlayer::load_with_options` and `queue_next_with_options` take a `SourceOptions` with the content keys, the other package directories and an optional `FrameRange` of composition frames, `in_frame` inclusive and `out_frame` exclusive or `None` for the end. Duration, position, stepping, seeking and `metadata_json` all count from the in frame, playback ends on the frame before the out frame, and a queued source takes over there, gapless as before. The sound is cut at the same frame boundaries to the sample, and subtitle cues keep their composition times. A range that is empty or ends past the composition fails the call with `frames <in> to <out> are not a range inside <source>, which is <length> frames long`. `load`, `load_with_packages`, `queue_next` and `queue_next_with_packages` are unchanged.
- **Screening playlist composition rows take in and out frames**: `RowItem::Composition` gains `in_frame` and `out_frame`, both optional, written as `inFrame` and `outFrame`. The format is version 2, and a version 1 file reads as version 2 with no ranges. `plan` takes a `CompositionLength` of frame count and frames per second for each composition in place of seconds, and a ranged row lasts as long as its range. A range that is empty or ends past the composition is a `RangeOutsideComposition` warning, and the row is planned for the part of the range inside the composition.
- **The grok player shows DCP pictures through a monitor ICC profile**: `GrokPlayer::set_display_profile` takes a profile file, or `None` for the built-in sRGB, and needs the `icc` feature. A profile change acts like a decode scale change: the paused frame is shown again through the new profile, and while playing the frames already decoded keep showing until their recoloured results replace them, so no frame is dropped. It applies to DCP X'Y'Z' only. IMF and plain RGB pictures keep their own transforms. With a profile set, a device batch asks the plugin for planes and the CPU colours them, and a change mid-batch ends the batch and begins one for the new transform. On this laptop's RTX 3060 a 4K DCP plays 32.5 to 36 fps with colour on the device and 16.9 to 18.3 fps with a profile set. `XyzToIcc` now runs one matrix into the profile's linear RGB and a per-channel output table read from littleCMS, in place of littleCMS on every pixel: every X'Y'Z' code lands within 0.82 of an 8-bit code value of littleCMS for sRGB, Display P3 and gamma 2.2 profiles, and a 4K frame takes 35 ms on one thread where littleCMS took 1.1 s. A profile that cannot be read, is not an RGB display profile, or converts out of the PCS through a lookup table (BToA or BToD tags) fails the call naming the file, and the transform in use stays. Postkit CI builds and tests `icc` on Linux, macOS and Windows.
- **`screening_playlist` holds a screening playlist and plans it**: a `ScreeningPlaylist` has a name and rows, each a `Composition` with its package directory, CPL id and title or an `Intermission` of a number of seconds on a still image or black, and any row can carry a local wall clock `start_time`. `read` and `write` keep it as JSON with a `version` field, and `read` refuses a version other than `PLAYLIST_FORMAT_VERSION` 1. A start time reads with or without seconds. `plan` takes the rows, the row to start from, the time now and each composition's length, and returns every row's expected start and end with the black wait before a scheduled row. A composition with no length is warned about as missing and counted as zero long, and a start time before the row before can end is warned about and starts at that end.
- **The grok player says why it dropped a frame**: `metadata_json` gains `dropped_frames_not_decoded`, the skipped frames that had not decoded when their slot ended, and `dropped_frames_scheduler_late`, the skipped frames that had decoded in time but that the scheduler thread woke too late to show. `dropped_frames` stays their sum. A frame decoded at one scale and then again at another counts as decoded from the first result.
- **The grok player plays a version file whose assets are in its original version**: `GrokPlayer::load_with_packages` and `queue_next_with_packages` take the other package directories, and every picture and MainSound asset the CPL names resolves through the ASSETMAP of the CPL's own package first, then of each other package in the order given, so reels from either package play in CPL order. `accepts_with_packages` answers for the same set. `load`, `queue_next` and `accepts` search the own package only. An asset no package lists now fails the load with `asset <id> is in none of the packages searched:` and the directories, where a reel missing from the ASSETMAP was skipped before, and `accepts` is false for such a CPL. `composition_timeline::resolve_composition` does the resolution, and `find_original_version_packages` returns the packages of a library that hold the assets the CPL's own package lacks, in library order, skipping the CPL's own package and stopping once every asset is found, or fails naming the ids no package holds.
- **The grok player plays a queued source straight after the loaded one**: `GrokPlayer::queue_next` opens the next source with its content keys while the current one plays, and `clear_queued` drops it. The decode pool decodes the queued source's first frames inside the same lookahead window, numbered after the current source's frames, and on the tick after the last frame the next source's first frame shows with the clock anchored where the last frame ends, so there is no black frame and no clock restart. A different frame rate or picture size needs nothing extra: the next source's frames follow at their own rate from that instant and each frame draws at its own size. The sound feeder reads the queued source's sound right after the current one, pads a source whose sound is shorter than its picture with silence and plays a source with no sound as silence, so the sound clock runs on across the boundary. Seeking, stepping and pausing keep the queue, and load and stop clear it. `eof_reached` is false while a source is queued, and play at the end goes on to the queued source. `metadata_json` gains `source`, the path playing, and `queued_source`, the path queued or null.
- **The grok player moves and recolours subtitles, and reports sound fallbacks**: `GrokPlayer::set_subtitle_presentation` takes a `SubtitlePresentation` with a `vertical_offset_percent` of the frame height, positive up, that moves every cue of the subtitle and caption slots, and a `colour` that replaces each cue's text colour, the colour the subtitle file sets included, while the outline or shadow keeps its own. The change composes the paused frame again. The offset is `BurnStyle::vertical_offset_ratio`, which `anchor` applies and stops at the frame edge, and at its default of 0 every burn places cues as before. `metadata_json` gains a `warnings` array with the sound fallbacks of the open stream: a named output device that is missing and a layout the device does not offer.
- **The grok player picks its sound device, channel layout and A/V delay**: `sound_output_device_names` lists the output devices by name, and `GrokPlayer::set_sound_output_device` plays on one of them, `None` meaning the default device as before. A name no device has plays on the default device and logs a `preview sound` warning. `set_sound_output_layout` takes a `SoundOutputLayout` of `Stereo`, the downmix the player played before, `FivePointOne`, `SevenPointOne` or `Automatic`, the widest of those the device offers. 5.1 and 7.1 route each DCP channel by its MCA label, or by the SMPTE 429-2 order when the MXF carries no labels, to the device's channel order, the alsa-lib and PipeWire order on Linux. HI, VI-N, sync, motion and sign language channels are dropped, a 5.1 device gets the rear surrounds on its surrounds, and a channel the source lacks is silent. A layout the device does not offer plays the stereo downmix with a warning. `set_sound_delay_milliseconds` delays the sound behind the picture, or advances it when negative, clamped to `MAXIMUM_SOUND_DELAY_MILLISECONDS` 10000 either way, and silence plays where a delayed sound starts before the composition. A device or layout change reopens the stream and a delay change restarts the sound, both at the frame on screen while playing.
- **The grok player has brightness, masks and scaling for screening**: `GrokPlayer::set_presentation` takes a `PresentationSettings` with a `brightness` gain on the displayed RGB, clamped to `MINIMUM_BRIGHTNESS` 0 and `MAXIMUM_BRIGHTNESS` 4, `PictureMasks` that black out the picture's top, bottom, left and right edges as fractions of its height and width, and a `PictureScaling` of `Fit`, `Fill` or `Native`. `Fit` is the letterbox the player drew before, `Fill` covers the surface and crops the overflow evenly, and `Native` draws one picture pixel per surface pixel, centred and cropped when larger. The GL and software renderers both apply them, the next `wants_redraw` returns true after a change so a paused frame redraws, and `picture_rectangle` reports the rectangle under the current scaling.
- **`kdm_store` picks the KDM a composition plays with**: `KdmStore::load` reads every KDM directly in a directory and names the files it could not read. `ingest` copies a KDM in and refuses one with the same CPL id and window as a stored one, and `remove` deletes one. `kdms_for` reports each KDM for a CPL as `Valid`, `NotYetValid`, `Expired` or `WrongRecipient` against a time and the player's certificate subject from `recipient_subject_name`, and `kdm_for_playback` returns the valid one that ends last. `KdmMetadata` gains `recipient_subject_name`, the KDM's Recipient X509SubjectName.
- **`package_library` lists the packages under watched folders**: `scan` finds every directory under the roots that holds an asset map, and `read_package` reads each CPL's id, title, duration, edit rate, standard and KeyId presence without opening a track file. `Library` keeps the packages with a verification verdict each in one JSON file, and a verdict left Verifying loads as Unverified. `refresh` rescans, keeps a verdict while the composition ids are unchanged, drops packages that are gone and reports the ones it could not read by path.
- **Queued jobs can be reordered**: `JobQueue::move_before` moves a queued job so it runs before another queued job, or next when `before` is `None`, and returns false when either is not in the queue. The jobs file order is now the list order: `load` puts a job at the position of its last record instead of sorting by id, and a move appends a `Queued` record for every queued job in the new order, so the order survives a restart. `RestServer::route_with_parameter_and_suffix` matches a prefix, one path segment and a suffix, so `/api/v1/jobs/` and `/move` match `/api/v1/jobs/7/move` and hand the handler `7`.
- **`job_queue` is now the one queue type**: `gui_job_queue` was renamed to `job_queue` and the old in-memory `job_queue` with its `priority` and `depends_on` is deleted. `GuiJobQueue`, `GuiJob` and `StoredJobState` became `JobQueue`, `QueueJob` and `JobState`. `JobInfo.status` became `state`, spelled as the variant name, and `Done` became `Completed`, with a jobs file that says `Done` still loading. `set_progress` puts a percent and a message on the running job's row, `get` returns the row for one id, and `JobInfo` derives `Deserialize` so a client can read the rows a daemon sends. A job `take_next` hands the worker is listed Queued and can be cancelled until `start` marks it running, where it was listed by nobody for that moment, and `cancel` of a finished job the worker has not cleared yet returns false instead of flagging the next job. `jobs_path` takes the full default path in place of the data dir, `QueueJob::output_dir` returns `Option<&Path>`, and `INTERRUPTED_MESSAGE` reads "the program stopped while this job was running".
- **A cinema frame under 16384 bytes is raised to that size**: a black or flat frame compresses to a few hundred bytes, and a Dolby DSS200 crashes on a frame that small. Under the cinema 2K and 4K profiles the encoder now decodes such a codestream, adds 0 or 1 to every 12-bit sample and compresses it again, on the CPU path and for the codestreams the accelerator plugin's batch hands back. A black 2K frame goes from 557 bytes to 27414 and a black 4K frame from 1232 to 179531. A frame whose bitrate target is itself under 16384 bytes is left alone, and so are a reversible encode and IMF picture.
- **The grok player plays encrypted essence given its content keys**: `GrokPlayer::load` takes `Option<ContentKeys>` as a second argument. Each encrypted picture reel decrypts with the key its MXF's KeyId names, and the frame read at load also checks the MIC, so a wrong key fails the load. Encrypted MainSound takes its key the same way and the sound feeder decrypts each edit unit. Encrypted essence given no keys is refused as before, and keys that do not cover a reel fail naming its KeyId.
- **`content_keys::ContentKeys` holds the keys from a KDM or a dcpwizard KEYS.json**: `from_kdm` unwraps a KDM with the recipient private key, `from_keys_json` reads every entry of a KEYS.json, and `from_options` takes the KEYS.json first, then a KDM with its recipient key. `decrypt_context` and `decrypt_and_hmac_contexts` build the asdcplib contexts for an MXF's KeyId. Keys are zeroed on drop and redacted in Debug output.
- **Black and frozen run detection during an encode is opt-in**: `detect_picture_findings` on `EncodeRunOptions`, `StreamEncodeOptions` and `CompressParams`, false by default, adds the `blackdetect` and `freezedetect` branch to the decode. Without it the branch is gone from ffmpeg's filter thread and `picture_findings` comes back empty. `detect_in_essence` is unchanged.
- **An encode threads setting sizes the encoder threads and the plugin's host threads**: `encode_threads` on `EncodeRunOptions`, `StreamEncodeOptions`, `CompressParams` and `StillHold` sets the pipeline's encoder thread count and `use_gpu_with_authentication` takes a third argument passed to grok as `grk_plugin_init_info::num_threads`, 0 meaning automatic for both. `encode_thread_count` returns the count the pipeline resolves.
- **`FfmpegInput::resolve` refuses a frame directory with no rate**: it takes `Option<FrameRate>`, a file ignores it as before, and a frame directory given `None` is refused naming the directory instead of playing at whatever rate the caller defaulted to.
- **`compare_frame_inputs` and `compute_vmaf_inputs` take a `ComparisonInput`**: an input carries an optional `FrameSpan`, and `FrameSpan::trim_filter` cuts it with `trim=start_frame=..:end_frame=..,setpts=PTS-STARTPTS` before the comparison, the same trim the IMF Wizard ProRes export builds.
- **`watch` holds the watch folder loop both wizards run**: `watch_directory` polls a folder and hands each master to the caller once two polls in a row measure it the same, and the unused `FileWatcher` with its `notify` dependency is gone.
- **`transcode` holds the cancellable ffmpeg runner both wizards run**: `run_ffmpeg_until_cancelled` runs an ffmpeg command, kills it and removes the partial output once the cancel flag is set, and `transcode` builds IMF Wizard's video to video command on it.
- **The grok player log names where playback frames decode**: `grok player: decoding on the device` or `decoding on the cpu` with the reason (gpu setting off, reduced resolution, no accelerator plugin), printed once per change. A device batch logs `device batch open` and `device batch closed` in place of the old `decode backend: cpu` line, which read as a switch to CPU decoding. Frames handed back to the CPU while an encode holds the device, or after the device declines a batch, get their own line once per transition.
- **Grok preview GL no longer copies the decoded frame into a texture store on macOS**: when the context has `GL_APPLE_client_storage`, the presenter keeps the composed `Arc` and `glTexImage2D` uses that buffer as the texture. That only applies when decode and the window share a GPU (Apple UMA). A discrete encode GPU with an iGPU display still copies through the host. Letterbox and `flip_y` still go through the shader. Other GL drivers keep the previous upload copy.
- **Every video encode decodes in process**: both stream encodes decode and filter their picture through ffmpeg-next 9 against the FFmpeg 8.1.3 LGPL libraries, on three threads, and the ffmpeg pipe is deleted with no fallback and no feature flag. On hercules (RTX 2080 Ti, Threadripper 3960X) the 4K Toms clip encodes at 106.8 fps in process against 60.8 fps through the pipe. Denoise runs `atadenoise` in process because `hqdn3d` needs a GPL build. A decode error fails the encode naming the frame, a filter the build lacks fails by name, and the reader refuses libraries whose major versions differ from its headers. The libraries and libmpv come from the PostPerfection/ffmpeg-mpv-builds v1.0.0 release, which CI installs with its action in place of setup-libmpv. A binary crate that links postkit emits `FFMPEG_DIR/lib` as a link search path from its own build script through `postkit-ffmpeg-link-search`, so a distro FFmpeg cannot win the link.

### Fixed
- **A video's 7.1 sound has the side pair before the rear pair**: ffmpeg gives a declared 7.1 track as L, R, C, LFE, Lrs, Rrs, Lss, Rss, and `EmbeddedSound::ffmpeg_arguments` passed that order on. Eight channels with no declared layout keep their order.
- **`edit_package` writes a new DCP title into the packing list**: the packing list still had the old title, which DCP-o-matic's verifier reports as an error. An IMF packing list is unchanged.
- **Streams ffprobe lists twice are read once**: ffprobe's csv and default output repeats a stream that also belongs to a program or stream group, which every `.ts` has, and with ffprobe 9 every `.mov` with a timecode track. `probe_video` failed on such a file, and `embedded_sound` read one mono track as two. The new `probe::ffprobe_json` reads the JSON output, where groups are separate, with `ffprobe_text` and `ffprobe_number` for its fields, and every stream reader in postkit uses it.
- **ffprobe is found on Windows**: `prores::has_ffprobe` ran `which`, which Windows does not have, so ProRes detection always failed there. It runs `ffprobe -version` now. `timeline::probe_source` returns an error that says ffprobe is missing from the PATH, where it used to say ffprobe cannot read the file.
- **The grok player reports its decode capacity with more than 32 decode workers**: the reading waited for one timed decode a worker, but keeps only the last 32, so a pool of more than 32 workers never read. It now waits for 32 at most.
- **A progress run prints its last line**: `ProgressLines` takes a zero total as no percent, so a start report of `0 0` no longer hides the final `3 3` of an encode that ends before its first progress tick.
- **The grok player's CPU pool decodes on the CPU**: `grok_decoder::decode_with_threads` is now `decode_on_cpu` and sets grok's `cpu_only`. Before, with the GPU plugin on, grok sent each full resolution frame from the CPU pool to the plugin one at a time, so after a kernel fault left a CUDA error on the device, the frames the player moved to the CPU went back to the device and the app exited. `decode` still lets the plugin take the frame.
- **`accelerated_frames` counts a batch-encoded frame once**: grok counts every frame its plugin encodes since 20.4.20, and postkit counted the encode batch's frames a second time, so a GPU encode of 24 frames reported 48. The wizards' `Frames on the device` job log line showed the doubled count.
- **The grok player falls back to the CPU when the device stops returning frames**: a device batch that returns no frame for two seconds while frames wait is ended, its frames decode on the CPU, and that player sends no more frames to the device. A plugin end that reports failure does the same. Before, the picture stayed black while the sound played. After `use_gpu`, grok's error messages print to stderr as `grok: ...`, where they printed nowhere.
- **An IMF IAB frame is capped at 16 MiB**: `iab::AtmosReader` read an AS-02 IAB frame through a buffer that doubled up to 4 GiB, so a crafted element length made it allocate and keep 4 GiB. A frame over 16 MiB now fails the read with the limit in its message, and the buffer is sized from the frame's element lengths. ST 2067-201 and ST 2098-2 set no IAB frame size, and 16 MiB is over twenty times the 128 uncoded 24-bit channels ST 2098-2 Annex C lets a frame render. asdcplib-rs also stops asdcplib's IAB reader writing past the frame buffer when the two element lengths sum past 4 GiB.
- **A remuxed Dolby Vision fixture keeps all its frames**: `dolby_vision::write_dolby_vision_fixture` encoded its base layer with B-frames, and a raw HEVC stream carries no timestamps, so `ffmpeg -c copy` to MP4 set each frame's pts to its dts. The MP4's edit list then hid the first 2 of the 6 frames, the duration read 4 frames, and an encode of it wrapped 3. The base layer is now encoded without B-frames, and the remuxed MP4 probes and decodes all 6 frames.
- **The decode capacity reads on a machine with few cores**: the reading waited for 8 timed decodes, and a paused change of scale or stereo output refills only the lookahead window, two frames per worker, so with 3 cores (the macOS runner) it stayed null for good. It now waits for one decode per worker, which a refill always gives.
- **The still path previews a 3D CPL**: `preview::resolve_picture` looked for a `MainPicture` with a prefix of word characters, so a 3D CPL's `msp-cpl:MainStereoscopicPicture` failed with no picture asset. It now reads through the `cpl_xml` picture and prefix patterns and shows the left eye, and the ASSETMAP, CPL tag, track file id and restore readers take the same hyphen-tolerant prefix.
- **A 3D CPL reaches the grok player**: a 3D reel's picture is a `MainStereoscopicPicture`, usually written with an `msp-cpl:` prefix, and the composition resolver read only `MainPicture` with a prefix of word characters, so a 3D CPL resolved to no picture, `accepts` was false and the host sent it to mpv. `cpl_xml` now holds the picture element pattern and the prefix pattern, which accepts a hyphen, and both the composition resolver and `package_library` read through them. Version file resolution and `find_original_version_packages` read pictures through the same resolver.
- **The grok player no longer drops a frame while it refills its decode window**: the scheduler read up to one codestream per decode worker before it ticked again, and with the decode workers busy on every core a batch took 30 to 100 ms, past a 24 fps frame period, so the clock skipped a frame after a decode scale change or a seek. It now reads the most urgent codestream and stops reading once the next frame is due.
- **A job is never missing from the list while it changes state**: `snapshot` and `get` read the running slot, the queue and the history under one lock, and `take_next`, `finish`, `cancel` and `stop_for_exit` move a job between them under the same lock, where a job that had just finished or been cancelled was in none of the three for the length of a jobs file write. The imfwizard REST server answered 404 for a job that had just failed on Windows, where that write is slow enough to hit.
- **A killed encode leaves an MXF that reads as unfinished**: an incremental picture wrap wrote straight to the final path, so a process killed mid-encode left a `picture_<uuid>.mxf` nothing could tell from a finished one. `IncrementalJ2kWrap` now writes `<name>.mxf.part` and renames it to `<name>.mxf` on finish, and `remove_part_written_mxfs` removes every `*.mxf.part` directly in a directory and returns the paths it removed.
- **A WAV past 4 GiB reads and writes**: `wav_io` read and wrote only plain RIFF, through hound, so a 5.1 feature's intermediates past 4 GiB came back truncated or were refused. `wav_io::read_chunks` walks RIFF, RF64 and BW64 with their `ds64` sizes, `WavReader` reads samples, and `WavWriter` writes RF64 when the expected payload passes what a RIFF header holds and plain RIFF otherwise, byte-identical to what hound wrote. `loudness`, `restore`, `audio_mix_matrix`, `upmix`, `mid_side`, `crossfade` and the PCM wrap's `parse_wav` read through it, and their WAV errors are `std::io::Error` instead of `hound::Error`.
- **A rotated or container-cropped source is sized as it plays**: `probe_video` reported the stored raster, while ffmpeg's decode applies the container crop and then turns a quarter-rotated source, so the picture plan scaled and padded the wrong shape. `probe::displayed_raster` reads the rotation and crop side data in that order and `probe_video` reports the result, so a 90-degree phone clip encodes upright at its own aspect.
- **An image list's pixel format is probed**: the stream encode probed a concat list without `-f concat -safe 0`, ffprobe refused the absolute paths, and every list decoded as an unknown pixel format. `probe_decode_pixel_format` passes the list's demuxer arguments.
- **The resumable encode runs its decode LUT**: a LUT passed with a caller's own filter chain was dropped, and a missing LUT file went unnoticed there. The LUT is appended after either chain and `decode_chain` checks the file for both encode paths.
- **A cap no frame can meet fails the run on grok 20.4.13 too**: grok now refuses to start a codestream whose layer budget is below the packet headers, and the encoder reports it as `grok cannot fit a frame under the N byte per-frame cap: lower the bitrate`, where grok 20.4.12 wrote the frame over the cap and the writer's own guard reported it.
- **`detect_hdr_type` decides from ffprobe's fields instead of substrings**: a BT.2020 SDR source, or an HLG one tagged BT.2020, read as HDR10 because the whole JSON was searched for `bt2020`, and a Dolby Vision or HDR10+ stream never matched because ffprobe 8.1 names their side data `Dolby Vision RPU Data` and `HDR Dynamic Metadata SMPTE2094-40 (HDR10+)`. The first frame's side data now names Dolby Vision and HDR10+, `color_transfer` smpte2084 names HDR10 and arib-std-b67 names HLG, and anything else is SDR. `hdr_type_from_frame_json` takes the ffprobe JSON text.
- **The macOS app sets `GRK_PLUGIN_PATH` to its own executable directory**: grok falls back to the executable's directory through `/proc/self/exe`, which macOS lacks, so a dmg that ships `libgrokj2k_plugin.dylib` in `Contents/MacOS` never loaded it. `set_packaged_gpu_plugin_path` now points `GRK_PLUGIN_PATH` there when the plugin file is present. Linux keeps `<exe>/../lib/<app>`, and Windows stays a no-op because no Windows package ships the plugin.
- **A slope hint 511 above a frame's own threshold no longer exceeds the byte cap**: grok narrows its rate search to 512 either side of the hint the caller passes, and that one hint made it disable rate control and write every coding pass, so the frame came out over the cap and the encode failed at the writer's size check. The search fix is in grok. postkit now encodes the same frame at every offset around the bracket edges through the FFI and checks the byte count does not move.
- **The grok player no longer drops frames when the OS wakes it late**: the scheduler slept until the next frame was due, and on the macOS CI runner a timed wait oversleeps by several times its length, so the scheduler woke after the frame's slot and counted a drop. While playing it now waits at most 4 ms at a time. Idle and paused waits are unchanged.
- **A grok preview decode scale change no longer drops frames**: switching between full, half and quarter emptied the decoded frame cache the way a seek does, so the picture had nothing to show until the first frames came back at the new scale, which the sound clock counts as dropped frames and the old wall clock showed as a freeze. The change now keeps every decoded frame, bumps the job generation so the queued jobs are resubmitted at the new scale, and lets results from jobs that started before the change still land. The window is re-requested at the new scale and each frame is replaced as its new result arrives, so the picture runs on the old scale for a moment instead of stopping. A change while paused holds the frame on screen until the current one is decoded at the scale that was asked for.
- **Grok preview sound no longer falls behind the picture**: the picture stepped on a wall clock while the sound queue drained at the device rate, and silence written on an empty queue never moved the sound's own position, so every starved callback pushed the sound later for good. The picture now follows the sound device's clock whenever a stream is live, a starved queue makes the feeder skip to the frame the device will reach when the queue drains instead of lagging, the queue holds half a second and fills from load rather than from the first play, and the stream asks the device for the PCM's own sample rate and linearly interpolates to the device rate only when no configuration supports it.
- **Windows grok_player tests no longer AV on WASAPI**: every `GrokPlayer` opened the default output device in `new()`, and GitHub's Windows runner has no usable device, so `tests/grok_player.rs` died with `STATUS_ACCESS_VIOLATION` after the first case. The stream is opened on the first Load that has MainSound reels, and a panic from cpal is treated as no device.
- **Grok preview plays the composition's MainSound**: the player took JPEG 2000 picture only, so a DCP with a sound MXF was silent while the picture ran. Load now resolves MainSound the same way it resolves MainPicture, reads the PCM with asdcplib, downmixes 5.1 to stereo (centre and surrounds at 0.707), and plays it on the picture clock. A missing device or a failed stream leaves the picture running.
- **`create_dcdm` escapes the LUT path for the filter graph**: a Windows drive colon ended the `lut3d` option, so `dcdm --lut` failed on every Windows path. The same `filter_option_path` the colour conversion uses now writes it.

### Added
- **Characters a font has no glyph for are refused**: `font_subset::characters_needing_glyphs` lists what the text cues draw, leaving out spaces, line breaks and zero-width and direction marks, `characters_missing_from_font` finds the ones a font file lacks, and `missing_glyphs_message` names up to eight with their code points and the first cue that uses them. `SubtitleBurn::new` refuses a character that no loaded font draws, since cosmic-text already draws a character from another installed face when the chosen one lacks it.
- **One subtitle loader for every format**: `subtitle_formats::load::load_styled_cues(path, frame_rate)` reads SRT, WebVTT, ASS/SSA, PAC, EBU STL, Spruce STL, SCC, FCPXML, MKS/MKV, DCP subtitle XML and Interop PNG subtitles into `ParsedCues { cues, warnings }`. `detect_subtitle_kind` picks the format from the extension, except that a file starting `WEBVTT` is WebVTT whatever its name and a `.stl` is EBU when bytes 3 to 6 are `STL` and Spruce otherwise. `frame_rate` is used only for Spruce STL frame counts. The grok player and `timeline::join_subtitles` load through it.
- **Text subtitles in any charset**: `subtitle_formats::text::decode_subtitle_text` reads a UTF-8 or UTF-16 BOM, and without one picks the encoding with `chardetng`. CR and CR CR LF line ends become LF, U+2028 becomes a line break, and BOM and right-to-left embedding marks are dropped.
- **Styled SRT**: `subtitle_formats::srt::parse_srt_styled` reads `<i>`, `<b>`, `<u>`, `{i}`, `{b}`, `{u}` and nested `<font color>` (hex with one, two or no `#`, `rgba()` and the 140 CSS colour names ffmpeg reads), and passes `{\...}` blocks to the ASS override reader. `srt_text_with_tags` writes the tags back.
- **WebVTT and Spruce STL**: `subtitle_formats::vtt::parse_vtt` skips the header lines and drops blocks with no timing line as the WebVTT parsing rules say, and reads the `line` and `align` cue settings, the `<i>`, `<b>` and `<u>` tags, the WebVTT colour classes such as `<c.yellow>`, and HTML entities. `subtitle_formats::spruce::parse_spruce_stl` reads Spruce STL with its `|` line breaks and `^B`, `^I`, `^U` toggles, counting frames at the given rate.
- **SCC**: `subtitle_formats::scc::parse_scc` reads CEA-608 pop-on captions, with a line of codes that has no timecode read as part of the line above.
- **ASS colour, size and position overrides**: `\c`, `\1c`, `\1a`, `\alpha`, `\fs` (relative to the Default style), `\pos`, `\r` and the legacy `\a` are read, SSA v4 decimal colours and legacy alignment are read, and a missing or `*` style falls back to Default. `MarginV` over `PlayResY` becomes `vposition`. `format_ass` writes cues back as ASS that `parse_ass` reads to the same cues, times rounded up to the centisecond.
- **Relative run size**: `StyledRun.font_scale` is the run's size against the base size, and `subtitle_raster` draws it.
- **EBU STL subtitles**: `subtitle_formats::stl::parse_stl` reads EBU Tech 3264 binary subtitles into `StyledCue`s through the `ebustl-parser` crate, with all five character code tables, italic, underline and teletext colour runs (white stays the default colour), the justification code as `align`, and the vertical position (VP) or row (MNR, 99 read as 12) as `vposition` from the anchored edge. Teletext control codes and row padding are dropped, comment subtitles are left out, and timecodes are kept as written. `deny.toml` allows EUPL-1.2 for `ebustl-parser`.
- **Atmos sync signal**: `atmos_sync` writes and reads the ST 430-14 sync signal a cinema processor locks a Dolby Atmos track to, frequency shift keyed packets on channel 14 of the main sound naming the sound asset and the frame. `EssenceType::PcmWithAtmosSync` wraps a sound MXF with it over channel 14, refusing sound that is not 24-bit 48 kHz, has fewer than 14 channels or runs at a frame rate the signal has no code for. `decode_atmos_sync_frame` reads the packets back out of one frame and fails on a bad sync word, edit rate or CRC. The packets and the waveform follow libdcp's.
- **`iab::qc` checks an IAB stream against the constraint sets of its package**: `StreamChecker::new` takes a `PackageKind`, `Dcp` for ST 2098-2 as a DCP carries it, ST 429-18 and RDD 57 Profile 1, or `Imp` for ST 2098-2 as an IMP carries it and ST 2067-201. `push_frame` takes one IABitstream frame as `AtmosReader::read_frame` returns it, and `finish` returns a `StreamReport`: per set a `ConformanceState`, Valid, ValidWithWarning or Invalid and never better than the sets it builds on, and a `Finding` per message with its severity, clause, occurrence count, the number of frames it occurs in and the first of them, plus a `StreamSummary` of the frame count, the first frame's format and the largest MaxRendered, bed count, bed channel count, object count and frame size. A frame that does not parse ends checking: the report carries its index and `IabError`, every set is Invalid, and a later push returns `CheckingStopped`. `check_stream` checks a whole stream. The messages are those of DTS's IAB validator, and a test holds all 148 of its validation streams to their reference verdicts. `iab::Frame` gains `reserved_sub_element_count`, `BedDefinition` and `ObjectDefinition` `ignored_sub_element_count`, and `ObjectDefinition` and `BedRemap` `pan_info_exists` and `remap_info_exists`, which say the sub blocks the bitstream carries.
- **The grok player switches between a package's Atmos and its main sound while it plays**: `GrokPlayer::set_sound_source` takes a `SoundSource`, `Atmos` by default or `MainSound`, and keeps it for every composition the session loads or queues after. A composition lacking the chosen track plays the other, and one without Atmos plays its main sound with no warning. A switch while playing or paused refills the device buffer from the other track at the frame the device has played to, so the picture neither stops nor seeks, and frame N of either track plays under picture frame N: Atmos with its renderer delay taken back as after a seek, and through the resampler when the two rates differ. The level meter names the channels of the playing track from the first block after a switch. The metadata JSON gains `sound_source`, "atmos" or "main", null for a composition with no sound, and `atmos_available`, true when every reel carries Atmos. The content keys of both tracks are checked at load, so a package that plays Atmos now fails to load when its main sound is encrypted and has no key, and a main sound whose first reel fails to open shows as a player warning.
- **The grok player plays a package's Atmos track**: when every DCP reel carries an AuxData of the Atmos data type or every IMF segment an IABSequence, the player renders it with `iab::Renderer` in place of the main sound, to the layout the sound device took (stereo, 5.1 or 7.1), routed to the device's channel order, through the resampler at 96 kHz, and metered by the rendered channels. Frame N plays under picture frame N to the sample: the renderer runs a frame ahead to take back its 255 sample delay, and a seek resets it and renders the frames before the target so the output matches continuous play. A frame that fails to read, parse, decode or render plays as silence and gives one player warning per distinct error, naming the first frame. When only some reels carry Atmos the main sound plays, with a warning naming the reels without it. An encrypted DCP Atmos track takes the KDM key its KeyId names and is refused as encrypted sound is without one. `composition_timeline::Composition` gains `atmos_by_reel`, the Atmos track files of each reel or segment with their trims, and `find_original_version_packages` looks for them too. `iab::AtmosReader::open` takes the content key in place of `ContentKeys`, `iab::atmos_writer_info` reads a track's KeyId, and a read error leaves the frame number to the caller.
- **The CPL writers write Atmos assets**: `DcpCplReel` gains `aux_data`, a `DcpAuxData` with its id, edit rate, duration, entry point, optional KeyId and DataType, which `DcpCpl::to_xml` writes as an `axd:AuxData` in the `ns::AUX_DATA` namespace after MainSound. `ATMOS_DATA_TYPE_UL` is the DataType of an Atmos track. `ImfTrackKind::Iab` writes an `iab:IABSequence` in the `ns::IAB` namespace (ST 2067-201) after the other sequences of its segment.
- **A timeline encode composites the layers and fills layer 0 gaps with black**: `run_encode_timeline` cuts the timeline at every clip start and end and source-overs each clip above layer 0, its alpha times its opacity, onto the fitted 16-bit RGB frame below before the colour transform, with an overlay's fit padded transparent. A gap on layer 0 is black at the raster of the picture options' fit and is refused without one. An overlay on a JPEG 2000 clip, a JPEG 2000 clip above layer 0 and an overlay whose source colour differs from the picture under it are refused by name. `pipeline::timeline_stretches` returns those cuts as `TimelineStretch`es, each with its frames, a `StretchBase` of a clip or black at a raster, and the overlay clips bottom to top, and `run_encode_timeline_stretch_and_wrap_picture` encodes one stretch with codestreams numbered from 0 and wraps it into its own track file as it encodes, the way `run_encode_and_wrap_picture` wraps one source. `join_subtitles` writes the cues in time order.
- **`timeline` builds one package from several trimmed sources**: a `Timeline` holds clips in order at one frame rate, each a picture source with an in point and an exclusive `out_frame`, its own sound (`ClipSound::Embedded`, `File` or `None`), an optional SRT, a `SourceColour` and a `PictureProcessing`, plus a `SoundTrack` that is per clip or one `Override` WAV, a timeline subtitle and `reel_starts` in timeline frames. `Timeline::read` and `write` keep it as JSON at `TIMELINE_FORMAT_VERSION` 1 and refuse any other version by number. `check` refuses an empty timeline, an out point at or before its in point, an in or out point past the source, a clip at another rate, and reel starts out of order, repeated, at 0 or at or past the end, naming the clip by number and path. `render_sound` joins the clips' sound into one 24-bit 48 kHz WAV, each cut to its frames from the sample its in point lands on and padded with silence, refuses clips with different channel counts, and returns `None` when no clip has sound. `join_subtitles` shifts each clip's SRT cues to its place, cuts them to its range and writes one SRT. `pipeline::run_encode_timeline` encodes the clips into one `j2k` directory numbered on from clip to clip, with one progress over the timeline and the clips' black and frozen runs at timeline frames. A clip's source colour and picture processing apply unless they are the default, where the run's options apply, and a frame range or extra picture filter in the options is refused. A J2K sequence or picture MXF clip has to cover its whole source. `shape` maps a one-clip timeline onto a one-picture build, `SingleClipBuild`: its in and out points as head and tail trims, the override or clip WAV as the sound, `silent` when the clip has no sound, the clip or timeline subtitle, and the reel starts as split frames. It refuses a clip with its own source colour or picture processing and a clip subtitle beside a timeline subtitle, which `refuse_two_subtitle_sources` also refuses on its own, and gives `TimelineShape::MultiClip` for more than one clip. `StreamEncodeOptions` and `CompressParams` gain `first_output_frame`, the number the first codestream is written as and the frame a subtitle burn counts from. `WavReader::skip_frames` and `subtitle_retime::format_srt` are new. `mpv_edl_uri` gives mpv one `edl://` source for the timeline: each clip trimmed to its in and out points, then the sound path as a second stream across the whole timeline when there is one. `clip_name` is public.
- **`output_protection` checks HDCP on the output a player window is on**: `drm_outputs`, moved from dcpscreen, reads the Linux DRM Content Protection property of the connectors matching a monitor name. `opm_outputs` asks Windows Output Protection Manager for HDCP on every output of an HMONITOR and reads it back over a signed session: RSA-OAEP with SHA-512 to the driver's certificate key, AES-128 OMAC-1 on every request and answer, random numbers and status flags checked. An internal panel (LVDS, embedded DisplayPort or UDI) is never asked for HDCP and counts as not protected. `OpmSessions` keeps the sessions open while every output reads HDCP on. Both modules give a `verdict` that plays encrypted content only when every output reads protected. The driver certificate chain is not checked against a Microsoft root.
- **`kdm_coverage` checks a KDM against a CPL**: `read_cpl_keys` reads a SMPTE or Interop CPL's id, title and every encrypted reel asset with its kind, asset id and KeyId, prefixed elements included, `find_cpl` finds a CPL by id through a package's ASSETMAP, and `check_kdm_coverage` returns a `KdmCoverage` that fails on a KDM for another CPL or an encrypted asset whose KeyId the KDM lacks, and warns on a KDM key no asset uses and on a key type that is not libdcp's for the asset kind. `package_library::cpl_standard` is public.
- **KDMs to a certificate file and certificates by vendor serial**: `kdm_distribution::certificate_fetch`, moved from dcpwizard-core, downloads a screen certificate by vendor and serial through the system curl and refuses anything that is not X.509. For Dolby and Doremi it also downloads the `.dcicerts.zip` or `.certs.zip` beside the leaf, read in memory up to 1 MiB, and returns its `chain.sha256.pem` leaf first, refusing a chain that does not start with that leaf. Without an archive, and for the other vendors, it returns the leaf alone. Before an sftp download it checks `curl -V`, and a curl without sftp, as Windows and macOS ship, is named in the error. `DistributionDatabase::issue_to_certificate` issues one KDM from a stored title or a DKDM to a recipient PEM with optional trusted device PEMs, a local window in an IANA zone and a formulation. It runs the booking checks first, refuses naming the rule, writes the KDM named as bookings name theirs and records it in the issues with no booking.
- **A certificate that came without its chain gets a KDM with a warning**: the screen checks pass a recipient or authorized device certificate that came alone, not self-issued, and warn `no chain: it came without its issuer certificates, so ST 430-2 rules 14, 15, 17, 18 were not checked`. Every other rule still refuses, and a chain that is present but broken still fails. `ChainContext` gains `lone_leaf`, `LoneLeaf::Refused` or `IssuerRulesNotChecked`, and `ChainReport` gains `issuers_missing`. `check_chain` lists the four rules as not checked with `NO_CHAIN_REASON`, and `inspect_certificate_pem` and `inspect_file` use the same option, so a lone leaf file inspects as passed with those rules not checked. The signer chain, a KDM's signer chain in `inspect_kdm`, and `validate_chain` keep refusing a lone leaf.
- **Inspect a KDM or a certificate file without a private key**: `certificate::inspect_file` reads a KDM or a PEM file by its content. `inspect_certificate_pem` lists every certificate leaf first, or in file order with the ordering error when they form no chain, each as a `CertificateDetails` with the full subject and issuer DN, serial, validity, key size, CA flag and path length, key usage, signature algorithm, thumbprint, dnQualifier and roles, plus the `check_chain` report. `inspect_kdm` adds the KDM metadata, its key ids with their types as text, the signer chain and the signature result, which reads failed with the error on a tampered KDM. `Display` gives the text both CLIs print. `xmldsig::extract_certificates` returns every certificate a signature embeds and the count that are not base64.
- **`flm_exchange::import_feed` refreshes a feed into the database**: it reads the feed's `FeedSyncState` with `DistributionDatabase::feed_sync_state`, which keeps one per SiteList URL in the new `feed_sync_states` table, runs `refresh_feed`, and `apply_feed_refresh` saves each fetched FLM as a cinema the way an FLM file import does. A caller can run the three steps itself to hold no database lock during the fetch, and `apply_feed_refresh` refuses a refresh whose starting state is no longer the stored one, since another refresh saved newer FLMs in between. The `FeedImportReport` holds the `CinemaSaveReport` of each imported facility, the facility ids gone from the feed, whose cinemas are kept, and the facilities that failed. A facility whose FLM cannot be saved is fetched again on the next refresh, and a feed that fails as a whole keeps its earlier state.
- **`planar_rgb_filter::PlanarRgbFilter` runs a filter chain in process**: `new(width, height, precision, filters)` builds one libavfilter graph for planar RGB frames of that size at 9, 10, 12, 14 or 16 bits, from filter items such as a `PicturePlan`'s, and `filter` takes three components in RGB order and returns the filtered width, height and components at the same depth. The samples ride in ffmpeg's `gbrp<depth>le`, so a crop or pad brings them back exactly and pad black is 0. The graph is reused for every frame, and a frame of another size is refused.
- **`measure_loudness` returns the short-term curve and the time of the true peak**: `LoudnessResult` gains `short_term_lufs`, every short-term value the pass reads, one per 100 ms starting with the window that ends at `short_term_first_seconds` (3 s), `short_term_step_seconds` (0.1 s) apart. A window of digital silence is None, which serializes as null. `true_peak_at_seconds` is the start of the 100 ms block that holds the overall true peak, read on the same streamed pass.
- **`kdm_distribution::expiry::bookings_ending_within` lists the bookings about to end**: it returns a `BookingEnding` with the booking, the cinema and the end in UTC for each booked cinema where the window, placed in that cinema's time zone, ends after `now` and no later than `now` plus the span. A cinema with no usable time zone is left out, as `expiry_report` lists it as not checked.
- **`kdm_distribution::flm_exchange` fetches FLMs from SMPTE ST 430-15:2017 feeds**: behind the new `flm-exchange` feature, `refresh_feed` takes a `Feed`, a SiteList URL with no authentication, HTTP Basic or a TLS client certificate, and the `FeedSyncState` the caller kept from the last refresh. It asks for the SiteList with If-None-Match and If-Modified-Since, reads only the SMPTE 2017 SiteList namespace and names any other namespace, such as the ISDCF one, in the error, and fetches the FLM of each facility that is new or whose `modified` instant changed, at the href resolved against the URL the SiteList came from after redirects. It returns the SiteList, or none on 304, the FLM text of each fetch, a failure with its reason for each facility that could not be fetched or whose FLM FacilityID differs from its SiteList id, the facility ids gone from the feed and the new state. A failed facility is fetched again on the next refresh. Credentials are refused on an http URL before connecting and sent only to the SiteList's scheme, host and port: with credentials, an FLM on another origin fails that facility and a redirect to another origin is refused. A redirect from https to http is refused, and an http href in a SiteList read over https fails that facility. Bodies stop at `MAXIMUM_RESPONSE_BYTES` 16 MiB, requests time out after `CONNECT_TIMEOUT` 15 s to connect and `REQUEST_TIMEOUT` 120 s in all, TLS 1.2 and 1.3 are accepted, and server certificates are checked against the webpki roots. Error text carries the URL, the HTTP status and the server's Error Token and Message, never the password or the key. The client is ureq 3 with rustls and ring.
- **A JPEG 2000 picture MXF is a create input**: `detect_input_type` classifies an `.mxf` that asdcplib reads as AS-DCP or AS-02 JPEG 2000 picture essence as `InputType::PictureMxf`, and any other `.mxf` stays `Video`. The pipeline unwraps it into `<output>/j2k` as `frame_00000000.j2c` onward and then handles that folder like a J2K sequence, so the frames are wrapped again without re-encoding and the J2K sequence refusals apply to it. `mxf_unwrap::probe_picture_mxf` returns the frame count, edit rate and stored size, and `mxf_unwrap::unwrap_picture_mxf` writes the codestreams with progress and a cancel flag. Both refuse an encrypted or a stereoscopic picture MXF by name.
- **`regxml::iab_descriptor_regxml` writes the IAB essence descriptor**: it spells an `IABEssenceDescriptor` and its one `IABSoundfieldLabelSubDescriptor`, as `asdcplib::as02::iab::MxfReader` returns them, as the RegXML an IMF CPL's EssenceDescriptorList carries, item for item the way the WAVE PCM descriptor is written.
- **`ffmpeg_input` reads a directory of frames as one ffmpeg input**: `FfmpegInput::resolve` turns a directory of numbered frames into an image2 pattern with `-start_number` from its first frame and `-framerate` from the rate the caller names, refusing a gap or a mixed name by the frame, and `frame_output` turns a directory output into numbered frames.
- **`convert_colour_input`, `compare_frame_inputs` and `compute_vmaf_inputs` take a resolved input**: each runs the same ffmpeg command as `convert_colour`, `compare_frames` and `compute_vmaf`, which now call them with the path as a file input.
- **`mxf_wrap` writes AS-02 Atmos as an IAB track file**: `EssenceType::Atmos` with `MxfStandard::As02` wraps `input_files`, one IA bitstream frame file per picture frame in order, through `asdcplib::as02::iab::MxfWriter` at the wrap edit rate and 48 kHz. It needs `mca_config` with empty labels, the spoken language and the `SoundfieldGroup`. It refuses encryption, and a frame file that is not a preamble followed by an IA frame. The `IABEssenceDescriptor` carries the wrap edit rate as its reference image edit rate and a -20 dBFS reference audio alignment level. The refusal "AS-02 (IMF) Atmos/IAB wrapping is not supported" is gone.

- **Component versions for the Settings page and the job log**:
  `component_versions::installed_components` returns the application, PostKit,
  Grok and FFmpeg versions. `mpv_render::client_api_version` reads libmpv's
  client API version.
- **Timed-text descriptor reads back as CPL RegXML**:
  `timed_text_descriptor::read_timed_text_descriptor_regxml` opens a wrapped
  AS-02 timed-text track file, takes the edit rate, container duration,
  ResourceID, NamespaceURI and UCSEncoding `asdcplib::timed_text::MxfReader`
  exposes, reads the descriptor's InstanceID and LinkedTrackID off the MXF
  header, and writes the DCTimedTextDescriptor RegXML an IMF CPL's
  EssenceDescriptorList carries so the entry matches the essence a validator
  reads back. `regxml::timed_text_descriptor_regxml` builds that XML.
- **IMF timed-text wraps declare an IMSC NamespaceURI**: the AS-02 timed-text
  wrap sets the descriptor's NamespaceURI to the document's `ttp:profile`
  (default `http://www.w3.org/ns/ttml/profile/imsc1/text`) and UCSEncoding to
  `UTF-8`, which Photon requires. AS-DCP subtitles keep the empty values as
  before. Needs the asdcplib-rs bump.

- **The wrapped MXF descriptor reads back as CPL RegXML**:
  `regxml::picture_descriptor_regxml` takes the `RgbaEssenceDescriptor` and the
  `Jpeg2000PictureSubDescriptor` that `asdcplib::as02::jp2k::MxfReader` reads
  back off a wrapped AS-02 JPEG 2000 track file, and writes them as the RegXML
  an IMF CPL's EssenceDescriptorList carries. The RGBADescriptor gets
  InstanceID, EssenceLength, LinkedTrackID, SampleRate, ContainerFormat,
  FrameLayout, StoredWidth, StoredHeight, ImageAspectRatio, PictureCompression,
  TransferCharacteristic, ColorPrimaries, ComponentMaxRef, ComponentMinRef,
  ScanningDirection, MasteringDisplayPrimaries,
  MasteringDisplayWhitePointChromaticity, MasteringDisplayMaximumLuminance,
  MasteringDisplayMinimumLuminance, VideoLineMap and PixelLayout, the last as
  eight RGBAComponent code and size pairs. The JPEG2000SubDescriptor nested in
  SubDescriptors gets its own InstanceID, Rsiz, Xsiz, Ysiz, XOsiz, YOsiz, XTsiz,
  YTsiz, XTOsiz, YTOsiz, Csiz, CodingStyleDefault, QuantizationDefault,
  PictureComponentSizing as one J2KComponentSizing per component, and J2CLayout.
  The optional items are written only when the descriptor carries them. Every
  item, both InstanceIDs included, comes off the MXF, so a validator comparing
  the two sees one descriptor twice. `regxml::urn_ul` and `regxml::urn_uuid` are
  the urn spellings, a UL as `urn:smpte:ul:` in four dot-separated groups and an
  InstanceID as `urn:uuid:`.

- **The wrapped sound MXF descriptor reads back as CPL RegXML**:
  `regxml::sound_descriptor_regxml` takes the `WaveAudioDescriptor` and the
  `McaLabelSubDescriptor` list that `asdcplib::as02::pcm::MxfReader` reads back
  off a wrapped AS-02 PCM track file, and writes them as the RegXML an IMF CPL's
  EssenceDescriptorList carries. The WAVEPCMDescriptor gets InstanceID,
  LinkedGenerationID, SampleRate, EssenceLength, ContainerFormat, Codec,
  LinkedTrackID, AudioSampleRate, Locked, AudioReferenceLevel, ChannelCount,
  QuantizationBits, DialNorm, SoundCompression, ReferenceAudioAlignmentLevel,
  ReferenceImageEditRate, BlockAlign, SequenceOffset, AverageBytesPerSecond and
  ChannelAssignment. Each MCA label nested in SubDescriptors is written as the
  SoundfieldGroupLabelSubDescriptor, AudioChannelLabelSubDescriptor or
  GroupOfSoundfieldGroupsLabelSubDescriptor its kind names, in the order the
  descriptor links them, and gets its own InstanceID, MCALabelDictionaryID,
  MCALinkID, MCATagSymbol, MCATagName, MCAChannelID, RFC5646SpokenLanguage,
  MCATitle, MCATitleVersion, MCAAudioContentKind, MCAAudioElementKind and
  SoundfieldGroupLinkID. The optional items are written only when the descriptor
  carries them, and SoundCompression is skipped while it is the all-zero UL
  asdcplib leaves it at.

- **A Dolby Vision test clip is built in process**:
  `dolby_vision::write_dolby_vision_fixture` encodes
  `DOLBY_VISION_FIXTURE_FRAMES` frames of 320x180 10 bit grey with ffmpeg's
  libx265, generates one RPU per frame with the `dolby_vision` crate for
  `DolbyVisionFixtureProfile::Profile5`, `Profile81` or `Profile84`, and
  suffixes each RPU to the slices of its access unit, so a caller gets an annex
  B HEVC file `read_dolby_vision` reports the profile of. The optional Level 6
  block and Level 1 `max_pq` set the mastering display and the peak the summary
  carries. dovi_tool is not involved, and a missing ffmpeg or libx265 comes back
  as an error rather than a panic.

- **Dolby Vision metadata is read in process**: `dolby_vision::read_dolby_vision`
  demuxes the HEVC stream through ffmpeg, parses every RPU with the
  `dolby_vision` and `hevc_parser` crates (MIT, from dovi_tool), and reports the
  profile, frame and shot counts, the Level 6 mastering display and content light
  levels, and the source peak an encoder should roll off from: MaxCLL when the
  RPU carries one, otherwise the highest Level 1 `max_pq` over the stream through
  the ST 2084 EOTF. A file that is not HEVC and a stream with no RPU both return
  `None` rather than an error, and a stream over 512 MiB is refused instead of
  being read into memory. `refuse_undecodable_dolby_vision` refuses profile 5 by
  name, since only the RPU can turn its IPT PQ c2 colour back into RGB.

- **The resumable video encode takes the source colour**:
  `encode_video_pipeline_resumable_with_mxf_feed` decoded every source as
  display RGB, so a caller handing it an HDR master with the DCDM transform in
  its parameters got swscale's yuv to rgb step instead of the explicit matrix
  and range the HDR path needs, 8 codes of 4095 under the addendum's reference
  white. It now takes a `SourceColour` like the stream encode does.

- **An IMF CPL can claim ST 2067-21:2020**: `ImfCpl::app2e_edition` picks the
  ApplicationIdentification and the MaxCLL/MaxFALL namespace, 2016 by default
  and 2020 for a package whose colour (HLG, COLOR.8) the 2016 edition does not
  define.

- **HDR sources encode to the DCI HDR Addendum**: `SourceColour::HdrDcdm` takes
  an HDR10, HLG or PQ P3-D65 master, linearises it with its own transfer
  function into absolute cd/m², rolls luminance above the DCI HDR colour volume
  off to 299.6 cd/m² with the BT.2390 knee while keeping chromaticity, clips the
  gamut to P3-D65 and writes the addendum's PQ X"Y"Z" code values, landing D65
  white at 299.6 cd/m² on the (2524, 2546, 2583) the addendum publishes and
  black at 0.005 cd/m² on its (60, 62, 65). `HdrSource::parse` reads `hdr10`,
  `hlg`, `pq-p3d65` and the aliases `pq-bt2020` and `hlg-bt2020`, and
  `HdrDcdmTransform::new` takes the grade's peak luminance, e.g. MaxCLL, which
  the roll-off starts from. The transform arrives as
  `FrameColourTransform::ToHdrXyz`, so the compressor's own X'Y'Z' transform
  stays off and the frames reach it already converted. The yuv to rgb step of
  the decode uses the source's BT.2020 matrix and range rather than the one
  swscale infers, and touches neither the transfer function nor the primaries,
  so ffmpeg never tone maps the grade away. A J2K sequence refuses the variant,
  as does a subtitle burn: an HDR master reaches the burn as PQ samples, where
  a display RGB bitmap would be the wrong colour.

- **A dashboard page at `/`**: the dashboard answered every path with JSON, so
  the port served the data and nothing drew it. `/` now returns a self-contained
  HTML page, no external assets and no framework, that fetches `/api/summary`,
  `/api/versions`, `/api/territories` and the new `/api/matrix` on load and
  renders the totals, a table of versions with title, type, territory, language,
  standard, status, uuid and KDM recipient count, and the territory by title grid
  as a table. `/api/matrix` answers
  `{"titles":["Feature A"],"rows":[{"territory":"US","cells":[true]}]}`, one cell
  per title in `titles` order, and both it and the `export_distribution_matrix`
  CSV are built by `distribution_matrix_at`, so the page and the export cannot
  disagree. `dashboard_response` returns a `rest_api::RouteResponse` carrying the
  content type, `text/html; charset=utf-8` for the page and `application/json`
  for the rest. `RestServer` labelled every response `application/json`, so it
  takes a second kind of handler now: `route_with_content_type` registers one
  that answers with a `RouteResponse` and `route` keeps taking the
  `(status, body)` handler it always did, wrapping it as JSON. `/health` keeps
  the endpoint list `/` used to answer with.

- **`SourcePreparation.watermark` and `StreamEncodeOptions.watermark`**: a
  second burn the encoder threads composite after the subtitles and before any
  colour conversion, for a visible mark held over a whole picture. It is the one
  preparation step that also reads a planar frame: an existing codestream
  decodes to planar components at its own precision, so `burn_planar` packs them
  into the rgb48 layout the burns read and shifts the result back, leaving a
  pixel nothing drew on exactly where it was. A planar frame with a source
  colour transform set is still refused, since that transform reads the packed
  frame. `StillHold.watermark` marks a held still the same way, and covering the
  whole hold it never breaks the repeat a cue change does.

- **`grok_player::GrokPlayer`** (feature `grok-ffi`): a second playback backend
  that plays JPEG 2000 sources through grok instead of handing them to libmpv,
  so a frame stepped in the preview and the same frame played back are the same
  pixels. It mirrors `MpvRenderPlayer`'s render-thread contract, and
  `GrokPlayer::accepts` says which sources it takes without decoding anything: a
  mono JPEG 2000 MXF, a DCP or IMP directory, a CPL, or a directory of `.j2c` /
  `.j2k` / `.jp2` files at 24 fps. Stereoscopic essence and encrypted essence are
  refused by name. A package plays as one timeline, every reel on its own reader
  with the trim its CPL states, converted from seconds at that reel's own rate.
  The stages are separate types with narrow interfaces: a timeline that reads
  codestreams, a decode pool, a compositor and a presenter, with one scheduler
  thread the only place that knows all four. It owns the readers and the clock,
  and the pool of one worker per core decodes ahead of it, each on a single grok
  thread, into a cache keyed by frame index; a seek, a stop, a load and a
  decode-scale change bump a generation number so results from before them are
  dropped. The clock never waits on a late decode: at each display time it shows
  the newest cached frame at or before the target and counts what it skipped in
  `dropped_frames`, what came late in `delayed_frames`. `set_decode_scale` picks
  the grok reduce level, `set_overlay` takes rectangles in full-resolution source
  pixels whatever the scale is, `set_subtitle_file` reads `.srt`, `.ass` and
  `.ssa` into a bottom slot and a top caption slot, `render_opengl` and
  `render_software` letterbox the picture identically and `picture_rectangle`
  says where it landed. A 2048x1080 cinema frame costs 179 ms on one grok thread
  and a 16-worker pool sustains 48 frames a second, so 2K plays in real time.
- **Device decode in `grok_player`** (feature `grok-gpu`): with grok's
  accelerator plugin switched on, the decode pool sends full-resolution frames
  to the device as one in-memory batch (`grk_plugin_batch_decompress_memory_begin`)
  and the plugin's own threads pull codestreams from the pool's queue, so the
  device pipeline stays full without the player handing over one frame at a
  time. A DCP batch asks for 8-bit sRGB and the device runs the X'Y'Z' to sRGB
  transform and packs the frame, so the host reads 21 MB a frame, expanding it
  to RGBA as it copies, and does no colour work. An App 2E batch hands the device its own transform instead, the
  `preview_colour::DisplayTransform` the host would have run: the 4096-entry
  transfer table, tone map included, and the gamut matrix. It comes back packed
  the same way, within 16 codes of the host render on 12 frames of 12-bit PQ
  Rec.2020 noise and identical on all but 1.7 samples in a thousand. A reduced
  decode, a frame the device declines and a frame in
  another colour than the batch's stay on the CPU pool, a batch ends when an
  encode wants the device or when its tail has stalled for half a second, and
  begins again on the next frame. `device_lease::DEVICE_LEASE` is the one
  accelerator: an encode waits for it and holds it, the player takes it only
  while no encode holds or waits. On a 4096x1716 DCP and an RTX 3060 laptop the
  device sustains 32.7 frames a second after a 1.35 s batch start, against 20.5
  for the 16-worker CPU pool, so 4K plays in real time; the MQ decoder kernel is
  24 of the 28 ms of device time a frame. On a 4096x2160 12-bit App 2E IMP it
  sustains 21.0 frames a second with the transform on the device, against 11.8
  with the planes coming back and the host tone mapping them, and 8.5 on the CPU
  pool.
- **`preview::display_frame_from_codestream`**: the one function that turns a
  codestream into a display frame at a given grok reduce level, for DCP X'Y'Z'
  or App 2E picture. `render_dcp_frame`, `render_imf_frame`, `play_dcp` and the
  player all call it, so no colour code is written twice.
- **`composition_timeline::read_composition`** and
  **`read_composition_from_cpl`**: the picture segments of a composition, path
  plus trim in seconds, which `mpv_source` used to keep to itself. The second
  reads one named CPL rather than whichever the ASSETMAP lists first.
- **`subtitle_raster::composite_rgb8`**: `composite_rgb48`'s alpha math against a
  packed 8-bit RGB frame, which is what a display preview holds.

- **`preview_colour`**: the IMF App 2E display transform, which the preview used
  to have only for Rec.709. `resolve_picture_colour` reads the essence
  descriptor's ColorPrimaries and TransferCharacteristic into a `PictureColour`
  and refuses only a UL it has no reading for; unsignalled colour still warns and
  reads as Rec.709. `render_display_rgb8` then linearises with that transfer
  curve, tone maps, matrices into Rec.709 and encodes at gamma 2.2. ST 2084 is
  the PQ EOTF in absolute cd/m², and the BT.2020 transfer UL is read as HLG,
  which is what an App 2E HLG master signals: its inverse OETF followed by the
  BT.2100 OOTF at system gamma 1.2 for a 1000 cd/m² nominal peak. Both are tone
  mapped with the ITU-R BT.2390 EETF from the mastering display's peak
  (`ResolvedPicture::mastering_display_max_luminance`, ST 2086's 0.0001 cd/m²
  steps, 1000 cd/m² when the descriptor signals none) down to a 100 cd/m² SDR
  peak. That EETF maps the source peak onto the SDR peak, so BT.2408 reference
  white at 203 cd/m² renders at 241 of 255 rather than at diffuse white, which is
  the curve working and not a defect. P3-D65 and BT.2020 primaries are matrixed
  into linear Rec.709 through XYZ with `colour::linear_rgb_to_rec709` and each
  channel clipped, and a subsampled frame's narrow-range YCbCr is converted to
  RGB first with the luma coefficients of the signalled primaries (BT.709's for
  P3-D65, which has none of its own). Every curve is a 4096-entry table and the
  8-bit encode a 256-entry threshold search, so no pixel pays for a `powf`, and a
  Rec.709 SDR frame comes out of the general path code for code identical to the
  shift by four it used to take.
- **`grok_decoder` reads 4:2:2 picture**: a component subsampled 2x horizontally
  or vertically is upsampled to the frame's own size by linear interpolation
  (output sample 2i is input i, 2i+1 the rounded mean of i and i+1, and the last
  one repeats its own sample), and `DecodedFrame::chroma_subsampled` says it
  happened. ST 2067-21 allows 4:2:2 only as CDCI, so that flag is also what tells
  the preview the samples are YCbCr rather than RGB. A component subsampled by
  anything other than 1 or 2 is still refused by name.
- **`grok_encoder::compress_yuv422_frame`**: one codestream from three planes
  with the chroma pair at half width, which nothing in the encode pipeline emits
  and the tests need to write a 4:2:2 track file to read back.

- **`colour::Rec709Transform` and `SourceColour::KeepRgbFrom(space)`**: a P3,
  Rec.2020 or LogC source converted to Rec.709 RGB before compression, which is
  the colour an App 2E picture carries. Per pixel it linearises the source's
  code values with that space's own curve, matrices them into linear Rec.709
  with the inverse of the Rec.709 matrix, clips each channel to the gamut and
  encodes at gamma 2.2, so a Rec.709 source comes back code for code and P3 red
  lands on Rec.709 red with green and blue at zero. An X'Y'Z' source is refused,
  since that is DCI picture rather than RGB, and ACES and ACEScg are refused the
  way the X'Y'Z' transform already refuses them.
  **`SourceColour::KeepRgbAfterLut(path)`** is the same Rec.709 RGB reached by a
  3D LUT that ffmpeg applies during the decode, the way `DciLut` reaches X'Y'Z'.
  Both keep grok's own X'Y'Z' transform off and the code streams RGB, both keep
  the run on packed RGB, and `encode_loaded_frames` refuses the LUT one because
  that filter runs inside ffmpeg's decode.
  `CompressParams.source_preparation.colour_transform` and
  `StillHold.colour_transform` now carry a `colour::FrameColourTransform`, which
  is either the X'Y'Z' transform or this one.
- **`colour::ColourSpace::P3D65`**: the P3 primaries with the D65 white, which
  is what a ST 2067-21 App 2E picture is mastered in, spelled `p3d65`, `p3-d65`
  or `displayp3`. Its matrix is computed from the SMPTE RP 431-2 chromaticities
  rather than stored rounded, so P3-D65 white reaches Rec.709 white exactly and
  a P3-D65 master needs no chromatic adaptation. Display-referred gamma 2.2 and
  the DCI scale the other display spaces use, so the X'Y'Z' path takes it too.
  `P3` is still P3-DCI, whose white is not D65.
- **`gui_job_queue::GuiJobQueue::stop_for_exit`**: cancels the running job,
  records the queued ones cancelled and waits for the worker to stop, for a
  wizard to call when its window closes. A process that exits with encoder
  threads still compressing crashes in grok's teardown and spends the next
  seconds writing a core dump.
- **`mxf_wrap::MxfTrackFile::hash_base64`**: the wrap's SHA-1 in the form a CPL
  or PKL declares, so a packager handed a wrapped picture can write its hash
  without reading the file a second time.
- **`grok_encoder::encode_video_pipeline_resumable_with_mxf_feed`**: the
  resumable video encode with the writer thread handing each codestream to an
  MXF feed as it lands, so a caller that encodes through it can write the
  picture MXF while the encode runs the way `pipeline::run_encode_and_wrap_picture`
  does, instead of reading the whole J2K directory back afterwards.
  `encode_video_pipeline_resumable` is that call with no feed.
- **`grok_encoder::use_gpu`, `use_cpu`, `gpu_active`, `accelerated_frames`**:
  grok's accelerator plugin, found through `GRK_PLUGIN_PATH`, the working
  directory or the executable's directory, encodes and decodes on the device
  after `use_gpu` (device 0, the plugin's first). Every compress and decompress
  in the process routes through it for the frames the plugin handles, a reduced
  decode or a tiled stream stays on the CPU, and `use_cpu` switches back. An
  encode runs as one batch through the plugin's pipeline rather than one frame
  at a time: the encoder threads submit into it and the writer thread collects
  the code streams the plugin hands back on its own threads. The first frame
  fixes the batch's shape, a shape or a set of parameters the plugin declines
  puts the run back on the CPU, and an encode with a PSNR target stays on the
  CPU because a frame over the byte cap is compressed again by rate. A decode
  still routes per call. `accelerated_frames` counts both the calls grok routed
  and the frames the batches got a code stream back for.
  `cargo test --features grok-gpu` runs the device round trip on a machine with
  the plugin, CI has no GPU. Needs a grok newer than v20.4.1, which has
  `grk_plugin_set_enabled`.
- **A source's own planar YUV reaches the device unconverted**:
  `probe::probe_pixel_format` reads the stream's pixel format, colour space and
  colour range, and `encode::choose_pipe_format` decides from those what ffmpeg
  writes to the pipe. With the accelerator on, a yuv420p, yuv422p, yuv420p10le
  or yuv422p10le source goes to the pipe as its own three planes and
  `grok_encoder::plugin_takes_frame` asks the plugin whether it takes that
  shape, by beginning a batch with the run's own compression parameters and
  ending it with no frame submitted. The plugin then upsamples the chroma,
  converts YUV to RGB and runs the X'Y'Z' transform on the device, and the code
  stream carries the 12 bits both the cinema profiles and App 2E are written
  at. A subtitle burn, postkit's own P3 or Rec.2020 transform, the HDR-to-DCI
  LUT, a filter chain that changes the pixel format or the colour, and a PSNR
  target each keep the run on packed RGB, since every one of them reads or
  rewrites the samples between the decoder and the compressor. ffmpeg decodes
  with `-hwaccel cuda` whenever the accelerator is on, whatever the pipe
  format. `EncodeResult.pipe_pixel_format` names what the pipe carried, and
  `tests/grok_gpu_yuv.rs` encodes a yuv420p clip through the plugin and decodes
  every frame back.
- **Packed RGB reaches the device interleaved**: `RawFrame::Packed` and
  `PipeFormat::PackedRgb` carry a `grok_encoder::SampleOrder`, so ffmpeg writes
  rgb48le or rgb48be and the run says which. `encode::pipe_format_for_run` runs
  `choose_pipe_format` and then asks the plugin about the source that survived
  it, planar YUV first and interleaved RGB after, so a run asks at most twice
  and only about a shape everything else already allows through. A little-endian
  frame reaches grok as the one buffer it came off the pipe in, as
  `GRK_SOURCE_RGB48LE`: the image's first component points at the buffer with
  the row pitch in 16-bit samples, the other two carry no data, and nothing is
  deinterleaved or copied on the host before submit. The plugin takes that
  source for a cinema code stream at 12 bits out of a 16-bit frame with the
  X'Y'Z' transform on, and declines a batch over a 16-bit source at 12 bits
  with the transform off, interleaved and planar alike, which leaves the IMF
  profile and the already-converted cinema colours on rgb48be with postkit
  deinterleaving into grok's component buffers. TIFF sequences take the same
  route: `TiffFrame::into_rgb48_frame` packs a still in either order and
  `encode_tiff_sequence_inprocess` asks the plugin once, at the first still's
  raster, before the loader threads start. `subtitle_raster::composite_rgb48`
  already read both orders and `colour::DcdmTransform::frame_rgb48_inplace` now
  writes both, so a burn and a source transform land the same either way.
  `tests/grok_gpu_rgb48le.rs` holds the device's interleaved encode of a video
  source and of a TIFF sequence to within 50 dB of the host's encode of the
  same frames, per component per frame.
- **`audio_mix_matrix::parse_named_audio_map`**: the `IN:OUT[@GAIN]` walk
  with a lane name taken wherever an output channel number is, which both
  wizards had a copy of. A `LaneVocabulary` holds the names each lane answers
  to, matched ignoring case, and the rule that turns the highest destination
  into an output channel count, so dcpwizard rounds a track up to 2, 6, 8 or
  16 channels and imfwizard writes as many lanes as the map named. Each
  wizard keeps only its own names.
- **`grok_decoder::decode_with_threads`**: `decode` with the grok thread count
  chosen by the caller, 0 for the shared pool and 1 for the calling thread. The
  4K fixture `cinema4k_grey_4096x2160.j2c` decodes on the pool, on one thread
  and at half size in the unit tests, which is the decode that crashed grok
  before v20.4.1 on arm64 macOS.
- **`hints`**: the advisory rules a job raises before an encode, which both
  wizards carried a copy of. `audio_level_hint`, `audio_language_hint` and
  `subtitle_hints` (a first cue before 4 seconds, a cue under 15 frames, a gap
  under 2 frames or an overlap, more than 3 lines, and a line over 52
  characters, replaced by the stronger hint at 79), over `Hint`, `AudioLevel`,
  `SubtitleCues` and `HintCue`. A format's own rule is a `CueRule` read over the
  same cue walk by `first_offence`, which is how dcpwizard's caption rules run.
  Rates are `f64`, so a composition at 23.976 counts frames at the rate it
  runs at.
- **`preflight`**: `check_burn_supported`, the four refusals both wizards made
  before drawing a burnt-in subtitle: the file is not there, it is also a
  timed-text track, the picture is a J2K directory, or the frames reach the
  encoder as X'Y'Z' already. `BurnTarget.frames_already_xyz` names the caller's
  own flags, which is all the two copies disagreed on.
- **`wav_io::channel_count`**: how many channels a WAV carries, without reading
  its samples. dcpwizard's `probe_channel_count` and imfwizard's
  `input_channels` were the same four lines and the same error.
- **`colour::parse_colour_space`**: the colour space a name written on a command
  line means, or None. It takes every spelling either wizard's own parser took,
  so `bt709`, `dcip3`, `dci-p3`, `ciexyz`, `2020`, `bt2020`, `ap0`, `ap1`,
  `alexa` and `arrilogc` all land where they look like they should, and the
  caller decides what an unknown name does.
- **TIFF sequences encode in process**: `encode::encode_tiff_sequence_inprocess`
  reads a sequence of 8, 12 or 16-bit TIFF stills on a small pool of loader
  threads (a quarter of the cores, at most four) into packed 16-bit frames and
  feeds the same encoder threads a decoded video uses, so a still sequence now
  gets the per-frame byte cap, a PSNR target under a cinema profile, the P3 and
  Rec.2020 transforms, a subtitle burn and the overlapped MXF wrap. The
  pipeline routes every TIFF sequence there unless a picture change needs
  ffmpeg's filters, and every other still format (DPX, EXR, BMP, PNG, JPEG)
  through ffmpeg's concat demuxer. A still that cannot be read fails the run by
  name. `TiffFrame::into_rgb48_frame` is the packing, and a 12-bit sample
  comes back exactly after the encoder shifts it down again.
- **`grok::write_tiff_rgb`**: an uncompressed RGB TIFF at 8, 12 or 16 bits a
  sample, the inverse of `load_tiff`, for an export that keeps the codestream's
  own precision. 12-bit rows are bit-packed and padded to a byte, and
  `load_tiff` now reads that padding, so an odd width round trips.
- **`DecodedFrame::interleaved_samples`**: the three decoded components pixel
  interleaved at the codestream's precision, what an image writer takes.
- **`encode::encode_loaded_frames`**: the loader pool behind the TIFF sequence
  encode, opened up to any caller that loads frames itself. `open_loader` runs
  once on each loader thread and returns what that thread loads a frame with,
  so a loader can hold its own MXF reader, and every frame gets the burn, the
  colour transform, the profile, the byte cap and the MXF feed a decoded video
  frame gets. `encode_tiff_sequence_inprocess` is now that with
  `grok::load_tiff` as the loader.
- **`encode::source_raster`**: the size of a container or of the first still of
  an image sequence, reading a TIFF itself since ffprobe cannot read a 12-bit
  one. Moved here from imfwizard so both wizards measure a source the same way.
- **`loudness::measure_true_peak_dbtp`**: the audio level hint's true peak,
  measured in process instead of by an ffmpeg loudnorm pass. Streams the WAV in
  one second blocks with one `Mode::TRUE_PEAK` meter per channel on its own
  thread, bit identical to a single meter over the whole file. On a 15 minute
  six channel 24 bit WAV: 1.0 s and 10 MB against loudnorm's 107.7 s and 177 MB,
  same -0.20 dBTP.
- **`POSTKIT_RENDER_TIMING`**: set to anything, the grok player prints one line
  to stderr every 96 uploaded frames with the mean, median and max milliseconds
  of the texture upload and of the whole `render_opengl` call, prefixed
  `grok player render:`. Unset, the player still takes the two `Instant`
  readings and prints nothing.
- **The tms upload logs in with an ssh key**: `TmsConfig` takes an optional
  `private_key`, with `private_key_passphrase` for a key that is stored
  encrypted, and sftp offers it through libssh2's `userauth_pubkey_file`. Only
  when no key is named does the password go out, so `password` is now optional
  and `validate` refuses a config carrying neither. An ftp config naming a key
  is refused outright rather than falling back to the password ftp sends in the
  clear, and Debug redacts the passphrase alongside the password. The host key
  is still checked before either credential leaves the client. The tests start
  an unprivileged sshd on a loopback port with a generated `AuthorizedKeysFile`
  and put a nested package through `SftpTransport`, then read every file back
  off the server's disk and compare its bytes and its path under the base
  directory, so the sftp path is proved by files on disk rather than by a fake.
  A second upload of the same package truncates what it replaces and leaves the
  files it no longer carries, a wrong key is refused as a login failure naming
  the user and the host, a mismatched host key is refused before the key is
  offered, and a package directory the server cannot write fails naming the
  file and the remote path.

### Removed

- **The Interop KDM writer**: `KdmConfig::format` and `KdmFormat` are gone, and
  every KDM is written as SMPTE ST 430-1 with the 138-byte key block, the
  TypedKeyId KeyIdList and the SMPTE KDMRequiredExtensions namespace, which is
  what libdcp writes. The Interop setting produced a SMPTE ETM document with its
  KDMRequiredExtensions renamed into the digicine namespace while keeping the
  SMPTE MessageType and the SMPTE-only elements, so it was not the digicine 2004
  document real Interop gear reads. The reading side is unchanged: `unwrap_kdm`
  and `parse_kdm` take the layout from the decrypted block length like libdcp's
  reader, so a 134-byte legacy block still unwraps, with no key type.

### Changed

- **`RestServer` parses the whole request, so a handler can read the body and
  the headers**: it read one line off the socket, matched the path exactly and
  handed the handler `(method, path)` and nothing else, which is why both
  wizards wrote their own server rather than use it. It now reads the request
  line, the headers up to the blank line and exactly `Content-Length` bytes of
  body, so a body arriving in a second TCP segment is no longer truncated, and
  a handler takes one `Request` carrying the method, the path, the headers with
  their names lowercased and the body. `Request::header` finds a header whatever
  case the client sent it in. A missing `Content-Length` on a POST is an empty
  body, two of them or a `Transfer-Encoding` is a 400, and a length over
  `MAX_BODY_BYTES` (1 MiB) is a 413 refused before anything is read. A header
  line over 8 KiB, more than 100 headers, or a body that is not UTF-8 is a 400.
  `route` and `route_with_content_type` still match the whole path and still
  take the two handler forms, `route_with_parameter` matches a prefix ending in
  a slash plus one more segment and hands the handler that segment, so
  `/api/v1/jobs/` reaches `/api/v1/jobs/7` and not `/api/v1/jobsXYZ`.
  `require_api_key(key, exempt_paths)` reads the key from `X-Api-Key` or
  `Authorization: Bearer` only, never from anywhere else in the request,
  compares it with `constant_time_eq` and exempts a path only if it is listed
  exactly. The key is checked before routing, so an unknown path answers 401
  rather than 404 to a caller without it. `bind` hands back the listener so a
  caller can read the address port 0 gave it and then `serve_forever` on it,
  where `start` still binds and serves in one blocking call. Each connection is
  handled on its own thread with a 30 second read and write timeout, where one
  slow client used to hold up every other.

- **An AS-02 PCM wrap writes the IMF MCA labels**: `wrap_pcm` refused an
  `McaConfig` on AS-02 with "MCA labels are only supported on the AS-DCP (DCP)
  PCM path", and now writes the labels. `McaConfig` gained
  `soundfield_group: Option<SoundfieldGroup>`, carrying the title, title
  version, audio content kind and audio element kind, which the AS-02 writer
  requires: it returns an InvalidArgument error without it. The AS-DCP writer
  ignores the field and takes the labels and the spoken language alone. Read
  back, `wrap_pcm_writes_imf_mca_labels_on_as02` finds ChannelAssignment
  `IMF_CHANNEL_ASSIGNMENT_MCA`, one AudioChannelLabelSubDescriptor per channel,
  and one SoundfieldGroupLabelSubDescriptor with the language and the four group
  items.
- **The grok player carries RGBA frames**: the decode pool expands every frame
  to four bytes a pixel with an opaque alpha, on the worker thread that decoded
  it or while it copies the device's rows, so the presenter uploads `GL_RGBA`
  into `GL_RGBA8` at unpack alignment 4. A 4096x2160 `glTexSubImage2D` costs
  2.3 ms as RGBA8 against 12.3 ms as RGB8 on this laptop's AMD display GPU
  (radeonsi, Mesa 25.3.6), 6.9 against 12.4 on llvmpipe and 5.4 against 6.6 on
  the NVIDIA card, so the render thread no longer spends half a 24 fps frame
  period in the driver's swizzle. Composing a frame with no overlay and no cue
  to draw hands the presenter the decoded buffer itself instead of the copy it
  made every frame. A cached 4K frame is 35 MB rather than 26, so the lookahead
  cache grows by a third. `subtitle_raster::composite_rgb8` takes the pixel
  pitch and leaves the fourth byte as it is.
- **`encode_video_pipeline_resumable` takes the source's pixel format**: the
  resumable encode ran ffprobe on the source for its pixel format and colour
  tags, a probe every caller had already made for the raster and frame rate.
  Both resumable entry points take a `probe::PixelFormatInfo`, and
  `probe::VideoInfo::pixel_format` hands one over from that first probe.
  `encode_video_pipeline` still probes for itself.
- **A plan's geometry runs on the picture the pipe carries**: `PicturePlan` no
  longer spells `format=gbrp16le` for its geometry, so a planar YUV pipe crops,
  scales and pads the source's own planes on their way to grok's accelerator
  plugin. On 1442 frames of 2048x872 yuv420p that plan costs 6.3 CPU seconds
  over the bare decode against 73.0 through `format=gbrp16le` to rgb48le. A
  packed RGB pipe runs exactly the chain it did: the conversion at the head for
  one of the 8-bit YUV formats `encode::is_eight_bit_yuv_pixel_format` names,
  and at `PicturePlan.geometry_format_position` for any other source with
  geometry. Every crop and pad offset a plan emits is now on the chroma grid,
  because ffmpeg's `crop` and `pad` round an odd offset down on a subsampled
  source and the picture would sit a column or a row off what the plan says.
  `encode::decode_chain` decides the arguments, the pipe format and the chain
  for the stream encode and the resumable video encode alike. Running the scale
  and the pad on the device instead, with `-hwaccel_output_format cuda`,
  `scale_cuda` and `pad_cuda`, was measured and left out: it saves 3.6 ms of CPU
  a frame and `scale_cuda`'s lanczos differs from swscale's by up to two codes
  of 255 with a mean bias of 0.6 code, 36.85 dB against the CPU run.
- **grok is pinned at the v20.4.6 release**: `grokj2k-sys` and CI both build a
  tag instead of a commit on master. 20.4.6 carries the display transform request
  the player's App 2E device decode uses.

### Removed

- **`ingest` is gone**: it matched camera RAW (ARRIRAW, R3D, BRAW, Canon
  Cinema RAW Light, Sony X-OCN) by file name or MXF header and refused every
  match, and transcoded ProRes and DNxHR through ffmpeg, which the wizards' own
  transcode paths already do.

- **Every grok command line path**: `encode::encode` (which passed a bitrate
  as grk_compress's ratio flag and declared no profile, so `create` refused its
  output), `encode_parallel`, `stream_encode_subprocess`,
  `grok_encoder::encode_pipeline_subprocess`, `grok::compress_file_subprocess`,
  `find_grk_compress`, `find_grk_decompress` and `grok_lib_path`, together with
  `StreamEncodeOptions.compressor_path` and `lib_dir`. Nothing in postkit
  spawns grk_compress or grk_decompress any more: encoding and decoding go
  through the linked library, so a build needs libgrokj2k and no grok binary.

### Fixed

- **A 4:4:4 App 2E CDCI master no longer shows its chroma planes as green and
  blue**: the preview took a frame for YCbCr only when the codestream was
  subsampled, and now reads the CDCI essence descriptor `resolve_picture`
  returns, taking the YCbCr matrix from its CodingEquations UL when it carries
  one.

- **An encode no longer hangs after its last frame**: `BoundedQueue::close`
  set the closed flag and notified without the queue lock, so an encoder
  thread that had just found the queue empty and read the flag as open went
  to sleep after the notify and never woke, and `encode_pipeline` waited on
  it forever. Seen on the macOS runner in dcpwizard's one-frame encodes
  (`markers_cpl.rs`, `multi_composition.rs`), where the producer closes the
  queue almost as soon as the encoder starts. `close` takes the lock first.

- **`compare_frames` and `compute_vmaf` run on Windows**: the stats file path
  went into the ffmpeg filter graph as is, where a drive colon ends the option
  and a backslash escapes the next character, so every comparison failed with
  "ffmpeg comparison failed". The paths are escaped for the graph now, and a
  failed ffmpeg run reports its last stderr line. The first escape used one
  backslash, which the graph parser consumed before the option parser split on
  the colon, so Windows still failed with "Invalid argument"; the colon now
  carries two, and a test runs ffmpeg on a path with a colon in it.

- **`compare_frames` returned "No frames compared" for every RGB video**: both
  stats parsers required the luma component keys, `psnr_y`/`psnr_u`/`psnr_v` and
  `Y:`, and ffmpeg writes `psnr_r`/`psnr_g`/`psnr_b` and `R:`/`G:`/`B:` when the
  input is RGB. DCP and IMF picture essence decodes to RGB, so the comparison
  worked on YUV sources and on no real package: every stats line was filtered
  out and the frame count came to zero. Both namings parse now, a line still
  needs `psnr_avg` (or `All:`) plus a complete component triple to count as a
  frame, and the unit tests are ffmpeg 8.1 stats for a yuv420p and a gbrp pair,
  pasted from runs. The two stats files also carried fixed names, so two
  comparisons at once read each other's output; each comparison now gets its own
  pair, named for the process and a counter.

- **`accessibility` checks the tracks each standard's instrument names**: the
  EAA and Ofcom lists required an HI mix channel and named no caption track at
  all, and Ofcom required sign-language video, so a package with a 5.1 bed plus
  HI and VI-N passed the EAA check while a captioned package without an HI mix
  failed it. The EAA names its access services in Annex I Section IV(b)(ii) and
  Article 3(6) as subtitles for the deaf and hard of hearing, audio description,
  spoken subtitles and sign language interpretation, and names no audio mix
  anywhere
  (https://eur-lex.europa.eu/legal-content/EN/TXT/PDF/?uri=CELEX%3A32019L0882).
  Ofcom's Code on Television Access Services names subtitling, audio description
  and signing, quotas of 80 to 90, 10 and 5 per cent of a schedule under
  Communications Act 2003 s303, and no mix
  (https://www.legislation.gov.uk/ukpga/2003/21/section/303). Ontario's
  Integrated Accessibility Standards Regulation reaches internet websites and
  web content only, and its s.14(4) schedule exempts WCAG success criteria 1.2.5
  Audio Descriptions (Pre-recorded) from the Level AA duty while 1.2.2 Captions
  (Prerecorded) is Level A and not exempt
  (https://www.ontario.ca/laws/regulation/110191). So `required_tracks` gives
  the EAA and Ofcom a closed-caption asset and a VI-N narration channel and AODA
  the caption asset alone, the HI mix is a recommendation under all three, and
  sign language is a recommendation under the EAA and Ofcom. None of the three
  instruments names a cinema deliverable, so every list stays this crate's own
  mapping of the access services an instrument names onto DCP tracks rather than
  a citation. The CVAA list is unchanged and was not re-read against its own
  instrument. `required_tracks_vary_by_standard` now pins all four required and
  all four recommended lists, and one test per standard builds a CPL holding
  exactly the tracks it requires, drops each one in turn and asserts the error
  finding names that track and the standard, and asserts every missing
  recommendation is a warning rather than a failure.

- **`convert_dv_mode` reads the RPU files dovi_tool writes**: every RPU in a
  `.bin` is escaped as an annex B NALU, and `parse_single_rpu`, `convert_rpu`
  and `convert_dv_mode` all called `DoviRpu::parse_rpu`, which does not clear
  the emulation prevention bytes, so converting a real extracted RPU failed
  with `Failed to parse RPU: CM v2.9`. The 6 frame RPU of a profile 8.1 fixture
  carries 83 of them, and so does the output of `dovi_tool generate`, so the
  conversion worked on nothing. All three parse with
  `DoviRpu::parse_unspec62_nalu` now, `parse_rpu_bin_file` hands each NALU over
  with its start code, and the written RPUs are escaped again through
  `write_hevc_unspec62_nalu`, where `write_rpu` left the payload raw for the
  next reader to mangle.

- **The sound descriptor RegXML spells `Locked` the SMPTE way**: the CPL entry
  wrote `<r1:Locked>true</r1:Locked>` where the SMPTE boolean type's values are
  `True` and `False`, so Photon reported every sound package's descriptor as not
  matching the track file's, that one item apart. `sound_descriptor_regxml`
  writes `True` and `False` now.

- **Canonical XML renders a namespaced attribute instead of refusing it**:
  `c14n` returned `c14n does not support namespaced attribute '<name>'` for any
  attribute carrying a prefix, so signing an IMF CPL failed outright: ST 2067-3
  puts `xsi:type="TrackFileResourceType"` on every track file Resource. A
  prefixed attribute is now written with the QName the source spells it with,
  and the attributes of an element are sorted by namespace URI then local name,
  which is Canonical XML 1.0 section 2.3 and what `xmllint --c14n` produces: the
  unprefixed ones come first in local-name order, the prefixed ones follow in
  URI order, never prefix order. The prefix resolves through the in-scope
  declarations, `xml` is bound to `http://www.w3.org/XML/1998/namespace` without
  a declaration, and a prefix with no declaration in scope is still an error
  naming the attribute.

- **An sftp upload refuses a revoked host key**: `@revoked` in known_hosts was
  ignored, because libssh2 reports no OpenSSH marker: a file holding a plain
  matching line and an `@revoked` line for the same key came back as a match and
  the login went ahead with the password. The check now reads the file itself
  before libssh2 sees it and refuses any key whose base64 blob a `@revoked` line
  carries, naming the file and the SHA256 fingerprint. It matches on the blob
  alone and ignores the hosts field, since a revoked host key is compromised on
  every host. A `@revoked` line with fewer than four fields fails with the file
  and the line number rather than being skipped. `@cert-authority` and every
  other line stay with libssh2.

- **The resumable video encode fails when ffmpeg fails**: the same hole on the
  path the dcpwizard CLI takes, a decode that produced nothing came back as a
  success with 0 frames and the wizard could only say no frames reached the
  wrap. It now carries ffmpeg's exit status and stderr tail like the stream
  encode does.

- **A stream encode reported success when ffmpeg failed**: `finish_detection`
  killed ffmpeg and threw its exit status away, and the stderr reader kept only
  the detection lines, so an unreadable source or a filter chain ffmpeg rejects
  gave `EncodeResult { success: true, frames_encoded: 0 }` and no output. The
  reader now also keeps the last 24 other stderr lines, `finish_detection`
  reports the status ffmpeg exited with on its own before the kill, and a stream
  encode fails with that status and those lines. A decode that produced no frames
  where frames were expected fails the same way. A run postkit stopped early,
  cancelled or windowed to a frame range, is unchanged: it killed ffmpeg itself,
  so the exit status says nothing.

- **A packaged trailer dropped its content**: `package_trailer` rendered the
  ratings card and the countdown leader at a fixed 1920x1080 and joined them to
  the content with `-c copy`, which the mp4 muxer cannot do with a ProRes `.mov`,
  so ffmpeg left the content out and exited 0 and the result was 168 frames of
  card and leader with `success: true`. The content is probed with ffprobe first
  and the card and the leader are rendered at its width, height and frame rate,
  so a 2048x1080 source no longer becomes a 1920x1080 DCP, and the card's title
  and rating scale with the height instead of sitting at 72 and 36 pixels. The
  three segments are re-encoded into `trailer_packaged.mp4` through the concat
  filter at CRF 10 in `yuv444p10le` with `-fps_mode passthrough`, and the joined
  file's frames are counted back with ffprobe and compared against the card,
  leader and content counts, a mismatch failing with the four numbers rather than
  reporting success. Where the content's frame rate and the requested
  `fps_num`/`fps_den` disagree the content's wins and the other is logged as a
  warning.

- **A late frame no longer fails the wrap**: the frames a wrap holds while waiting
  for the next one in order were capped at four per core, and a GPU encode on a
  loaded machine ran 66 frames ahead of one late frame and failed with "64 frames
  are held waiting for frame 6509, which is not coming". The cap is memory now,
  1 GiB of held codestreams, so only a frame that never arrives trips it.
- `grok_decoder::decode_with_threads` had no refusal stub for a build without
  the `grok-ffi` feature, so anything calling it failed to compile there.
- `preview::read_j2c_frame` kept the whole `MAX_FRAME_BYTES` allocation after
  truncating to the frame's real size, so holding a window of codestreams cost
  8 MB each.
- **A cancelled encode never returned**: the producer blocks pushing into the
  full frame queue while the encoder threads compress, and a cancel made those
  threads leave without draining or closing it, so the producer waited forever
  and a GUI that cancelled a build then hung on exit behind the blocked job. An
  encoder thread that leaves on cancel now closes the queue, which is what wakes
  the producer. A unit test cancels a run from inside the producer once the
  queue is full and requires the pipeline to return.
- **The encode aimed at a compression ratio and missed the bitrate**: a caller
  with a bitrate divided the source raster's bytes by it, but the picture is
  padded to its container before grok sees it, and grok computes its own budget
  as `numcomps * prec * pixels / (ratio * 8)` on the image after its cinema
  transform. A 2048x872 source in a 2048x1080 container gave grok a budget of
  1,483,500 bytes for a 1,197,917 byte request, 24 percent over. Nothing bound
  the codestreams below the DCI cap either, because both allocation sites passed
  `max_bytes: 0`, so grok never got the cap as `max_cs_size` and a feature
  failed at frame 408 with "codestream ... is 1312856 bytes, over the 1302083
  byte per-frame cap". `CompressParams.target_codestream_bytes` is now the bytes
  per frame the allocation aims at, threaded from `EncodeRunOptions` and
  `StreamEncodeOptions`, and one `rate_allocation` turns it into the ratio grok
  needs from the image geometry grok will see and hands grok `min(target, cap)`
  as `max_cs_size`. Both the CPU compressor and the accelerator plugin's batch
  size their frames through it, so neither can drift. On the frame that failed,
  a 995,328 byte target lands at 995,262 bytes, the same size grok's own CLI
  writes in cinema mode at ratio 10, and a 1,197,917 byte target under a
  1,302,083 byte cap lands at 1,197,821. With no target the ratio is passed as
  it was, and the cap now reaches grok either way, so a codestream over it is
  the writer's guard catching a cap grok cannot meet rather than a bitrate
  nothing bounded.
- **The loudness passes could not read a packaged sound MXF**: `measure_loudness`,
  `measure_leq_m` and `measure_true_peak_dbtp` opened their input through hound,
  so a QC report handed a `sound_<uuid>.mxf` got "wav i/o: Ill-formed WAVE file:
  no RIFF tag found" instead of a measurement. The container is now detected by
  content: hound first, and a file with no RIFF tag is opened as a PCM MXF
  through `asdcplib::pcm::MxfReader`, one edit unit at a time, batched to about
  a second of audio per block. Anything that is neither still fails loud. On a
  15 minute six channel 24-bit track the MXF reads 2.20 s and 10.7 MB against
  the WAV's 2.15 s and 11.1 MB, and the same Leq(m) within 0.0002 dB. Encrypted
  essence is not decrypted, it fails with asdcplib's error.
- **Probing a video decoded every frame of it**: `probe::probe_video` counted
  frames with `ffprobe -count_frames`, a software decode of the whole file that
  took 181 s on an 888 s 2048x872 H.264 feature, as long as the GPU encode of
  the same film, with nothing logged while it ran. The count is now the video
  stream's own duration at its frame rate (1442 on a 60 s cut, 21312 on the
  feature, both exact), which ffprobe answers in about 20 ms. `-count_packets`
  is the fallback for a stream without a duration only, because an MP4 edit
  list trims packets it still counts: the same 60 s cut holds 1508 packets.
- **A DCI LUT path with a colon or a comma broke the decode**: `decode_filters`
  put the `.cube` path into the `lut3d` filter as it was, and ffmpeg's filter
  graph reads a colon as the end of an option and a comma as the end of a
  filter, so every Windows path with a drive letter failed with "Error applying
  option 'clut' to filter 'lut3d'". The path now goes through the same
  quoting and escaping the subtitle burn already uses for its file name.
- **Untransformed RGB frames were compressed without the component transform**:
  the grok image the encoder threads build for a planar or packed RGB frame was
  labelled sYCC, and grok switches MCT off for that colour space with a warning
  and writes the code stream without it, so every encode whose frames reach the
  compressor untransformed (an IMF `KeepRgb` encode, `AlreadyPq`, the DCI LUT
  and the P3 or Rec.2020 source transform) ignored `CompressParams.mct`. The
  cinema encode with grok's own X'Y'Z' transform was not affected, since that
  transform relabels the image. The image is now labelled sRGB, which is what
  the samples are, and MCT follows the parameters on every path.
- **Every 8-bit YUV source was compressed about two codes low**: swscale
  converts an 8-bit YUV pixel format straight to `rgb48be` at 8 bits, so the
  frames on the packed RGB pipe carried a level error of about two codes of
  255. A yuv420p frame of Y=126 Cb=Cr=128, whose exact limited range BT.601
  conversion is 128.08 of 255, came off the pipe at 0x7e7e per channel, 126
  times 257, and 0x4080c0, exactly 63.77, 128.38, 193.09, came off at 62, 127
  and 192 times 257. No `-sws_flags` value converts it any better.
  `encode::decode_filter_chain` now inserts `format=gbrp16le` ahead of every
  other filter when the pipe is packed RGB and `probe::probe_pixel_format` read
  one of the formats `encode::is_eight_bit_yuv_pixel_format` names, so
  everything downstream of the decoder runs at 16 bits, the packing to rgb48
  included, and those two colours arrive at 0x8016 and at 0x3fc6 0x8063 0xc119,
  each within 200 codes of 65535 of exact. The conversion has to go first
  because the HDR-to-DCI LUT takes RGB input and ffmpeg would otherwise convert
  the frame to 8-bit RGB for it, through the same 8-bit path. It costs about
  2.5 core milliseconds a frame at 2048x872, and the pipe format is still
  decided on the chain before the insertion, so a run that would have taken the
  source's own planes still takes them. A 10-bit YUV source already took
  swscale's high depth path, an RGB source has no matrix to apply, and the
  device converts the planar YUV it is handed itself, so none of those three
  changed. The one still on the old path is `still.rs`, which decodes a single
  still through its own ffmpeg call, so a JPEG still is still converted at 8
  bits. `tests/grok_gpu_yuv.rs` measures a device encode against a host encode
  of the same clip: the two 8-bit cases sat 45.2 dB apart and now clear the
  50 dB floor at 51.7 and 55.5 dB.
- **A wrap held the whole track file in memory**: the J2K, Atmos and
  stereoscopic wraps read every codestream into one `Vec<Vec<u8>>` before
  writing a frame, `wrap_pcm` read the whole WAV, and `compute_hash_and_size`
  read the finished MXF back with `fs::read` to hash it, so wrapping a feature
  needed tens of gigabytes and was killed instead of returning. Each of the
  four now reads one frame at a time inside its write loop, `parse_wav` takes a
  `Read + Seek` and skips past every chunk body instead of a slice of the whole
  file, and the hash runs over 1 MiB reads. `wrap_pcm` also cast the WAV data
  length to `u32` before dividing it into audio frames, so a data chunk past
  4 GiB wrapped round to a short frame count and the rest of the sound was
  dropped without an error: `WavFormat.data_len` is a `u64` and the division
  happens there. `tests/mxf_wrap_memory.rs` counts every allocation through a
  global allocator and holds each wrap to a quarter of the essence it writes.
- **No 4K frame could be compressed**: every DCP encode asked grok for the
  Cinema 2K profile whatever the raster, and grok refuses a frame past
  2048x1080 under it, so a 4K encode died at "Failed to initialize Grok
  compressor" and a 4K DCP was never buildable. A plain cinema profile now
  resolves to 2K or 4K by each frame's raster through `j2k::rsiz_for_raster`,
  and a frame past 4096x2160 is refused naming the raster. The wrap check that
  a 2K codestream fits 2048x1080 was already there, so nothing wrong could have
  shipped, nothing 4K could ship at all.
- **The DCDM review movie played at whatever rate ffmpeg picked**:
  `export_dcdm` now takes a `FrameRate` and passes it as an input option, so
  the movie plays at the rate the caller asks for. The concat list's frame
  durations never reached the output, which came out at the concat demuxer's
  default 25 whatever the DCDM was, and the earlier fix that wrote 24 into the
  list did not change that.

- **A producer that stopped short hung the encode**: `encode_pipeline` waited
  for `total_frames` codestreams, so a decoder that ended early or a loader
  that failed left the pipeline sleeping forever. It now waits for the frames
  the producer actually handed over.

- **Every encoder entry point carries the IMF profile**: `StreamEncodeOptions`
  learned the Rsiz and `KeepRgb` a release ago, but the pipeline, the parallel
  image-sequence encoder and the still hold all built their own compress
  parameters and left both at the cinema defaults. `EncodeRunOptions.rsiz`
  forwards into both `StreamEncodeOptions` the pipeline builds,
  `encode_parallel` takes the Rsiz, the frame rate and the source colour, runs
  grk_compress in its cinema mode for a cinema Rsiz and passes `-Z` for any
  other, with `--xyz` only for a colour that asks for it,
  and `StillHold.rsiz` sets `CompressParams.profile`. `encode_parallel` refuses
  an IMF Rsiz with the X'Y'Z' transform, as the in-process encoder already did,
  and the image sequence branch of `reject_unsupported_colour_path` now lets
  `KeepRgb` through, since grk_compress compresses those frames as they are.
  grk_compress writes each codestream at the precision of the file it read, so
  an IMF image sequence starts at 12 bits. `tests/imf_encode.rs` covers each
  entry point from the written codestreams only: the declared Rsiz, 12-bit
  components, and a red frame that decodes back to 4095,0,0 (4048,0,0 for the
  compressed hold), where an X'Y'Z' encode leaves all three components large.

- **The preview shows IMF App 2E picture**: `extract_frame` had no display path
  for RGB samples, so an App 2E frame went to ffmpeg and an encrypted one was
  refused outright. A codestream declaring an IMF profile now takes
  `render_imf_frame`: the same resolve, decrypt and grok decode the DCP path
  uses, and then the 12-bit RGB code values to 8-bit sRGB with their low four
  bits dropped, no matrix and no curve, because Rec.709 and sRGB share primaries
  and white point. Every read now picks its asdcplib reader from the essence
  type, AS-DCP or AS-02: the AS-DCP reader opens an AS-02 file and then fails
  every `read_frame`, which is what `frame-extract` on an IMP hit. The colour is
  read off the essence descriptor's ColorPrimaries and TransferCharacteristic,
  and anything the pass-through would show wrong is refused by name: ST 2084
  (PQ), the BT.2020 transfer, P3-D65 and BT.2020
  primaries, any UL the module does not know (HLG lands here), and a codestream
  that decodes at some depth other than 12 bits or with other than 3 components.
  A descriptor that signals no colour warns and is taken as Rec.709, since
  packages exist that signal nothing. Encrypted App 2E essence follows the same
  key rules as the DCP route. `tests/imf_preview.rs` wraps a pure red Rec.709
  frame AS-02 and asserts every pixel of the extracted PPM is 255,0,0, where the
  DCDM inverse would have given 255,0,70, and asserts the refusal on the same
  frame and on the real Netflix codestream wrapped as P3D65 PQ.

- **A conformance test that reads the App 2E track file back**:
  `tests/app2e_conformance.rs` encodes a pure red Rec.709 frame under an IMF
  Rsiz, wraps it AS-02, and then asserts only against the written MXF, so an
  encoder that agrees with itself cannot pass it. From the file it reads a
  12-bit RGB pixel layout with component max reference 4095 and min 0, an IMF 2K
  lossy PictureEssenceCoding label rather than the cinema 2K one a DCP encode
  would have produced, BT.709 primaries and BT.709 transfer, a sub-descriptor
  whose Rsiz is an IMF profile with three 12-bit components at 1:1, and a frame
  that decodes back to 4095,0,0 at the centre pixel, where an X'Y'Z' encode
  would leave all three components large. Two real codestreams come with it in
  `tests/fixtures`: a 64x64 DCI cinema frame at Rsiz 0x0003 and frame 0 of the
  picture track of Netflix Open Content's Sol Levante IMF at Rsiz 0x0536, which
  parses as 12-bit RGB, decodes at reduce 2, and wraps as the
  `IMFProfile_4K_Lossy_6_3` label the Netflix CPL carries. The three refusals
  below have a test each.

- **The J2K encoder can write IMF picture, not just DCI cinema**: every
  codestream it produced declared Rsiz 0x0003 and carried X'Y'Z' samples, which
  is why imfwizard shipped IMPs whose App 2E picture was cinema essence under an
  IMF label. `j2k` now composes an IMF Rsiz: `ImfProfile::for_raster` picks 2K,
  4K or 8K from the picture size, `imf_levels` reads the main level off the
  sample rate and the sub level off the bit rate, and `imf_rsiz` puts the three
  together, so 3840x2160 at 24 fps under 800 Mb/s comes out 0x0536, the Rsiz a
  real Netflix App 2E picture carries. A raster or a rate past the top level is
  refused rather than clamped, and a sub level of 2 or more raises the main level
  to two above it, which Table A.53 requires. Given an IMF Rsiz the in-process
  encoder shifts each sample down to 12 bits and declares that depth, because
  grok only reduces precision itself as part of the X'Y'Z' transform the cinema
  profiles run, and leaves the code block size, progression, layer count and
  wavelet to grok's own IMF parameters. An IMF profile with the X'Y'Z' transform
  still set is refused by name, as is one on the subprocess encoder, which hands
  grk_compress 16-bit frames it has no way to reduce. `SourceColour::KeepRgb`
  compresses display RGB untouched for picture whose descriptor names the colour,
  and `StreamEncodeOptions.rsiz` carries the profile into both encoders,
  defaulting to the cinema 2K they wrote before. Nothing in either wizard selects
  an IMF profile yet.

### Fixed

- **Image-sequence DCPs declared Rsiz 0x0000**: `encode_parallel` never handed
  grk_compress a cinema profile, because grok refused every still under 12 bits
  under one, so the codestreams carried no profile and `validate_dci_header`
  rejected them at the AS-DCP wrap. A cinema Rsiz now runs grk_compress in its
  cinema mode (`-w`/`-x` with the frame rate and, when a cap is set, the bit
  rate), and grok, from the release after v20.3.13, widens an 8-bit still to
  12-bit X'Y'Z' and keeps a ratio tighter than the DCI cap.
  `parallel_encode_honours_the_ratio_and_the_cap` reads a codestream back: Rsiz
  0x0003, three 12-bit components, and `validate_dci_header` passes.

### Changed

- **`loudness::measure_loudness` and `measure_leq_m` measure in process**: no
  ffmpeg, so the input is a WAV (PCM 8/16/24/32-bit integer or 32-bit float,
  whatever hound reads). `measure_loudness` makes one streamed pass that feeds
  a `Mode::TRUE_PEAK` meter per channel and one `Mode::I | Mode::LRA` meter
  over every channel, reading short-term loudness at R128's own 100 ms cadence
  as the mean of the meter's 100 ms energies, and returns the integrated
  loudness, the range, the true peak and the largest short-term window. On a
  15 minute six channel 24-bit WAV: 2.0 s and 21 MB against the two ffmpeg
  passes' 101.2 s and 177 MB, with integrated -17.64 LUFS against loudnorm's
  -17.68, LRA 24.06 against 24.00, true peak -0.20 dBTP against -0.20, and a
  short-term max of -9.39 LUFS against the ebur128 filter's -9.4.
  `measure_leq_m` streams the same reader.

- **Leq(m) sums the corrected channel powers**: `measure_leq_m` and a
  `LoudnessTarget::LeqM` gain plan weight each channel on its own, scale its
  energy by the channel's correction for its DCP channel index, and sum the
  channel energies. The corrections are leqm-nrt's, the ones DCP-o-matic passes
  it: L, R, C and LFE at 0 dB, Ls, Rs, Lc, Rc, BsL and BsR at -3 dB, and HI,
  VI, motion data, sync, sign language and the unused channel at -144 dB, so a
  narration or sync channel contributes nothing. A mono or stereo file is
  unaffected, both its channels sit at 0 dB. Multichannel numbers move: a
  15 minute 5.1 WAV reads 80.36 dB where the mean-of-channels downmix read
  70.19 dB and ffmpeg's `-ac 1`, which summed the layout at near unity, read
  84.00 dB. On one tone across a 5.1 layout the sum matches leqm-nrt to six
  decimals (6.991762 dB over the same tone in mono, against the
  10*log10(4 + 2*10^-0.3) the corrections predict). `measure_leq_m` and the
  `leqm=` gain target now weight a file the same way, so a QC report and an
  adjustment agree on what it measures. Each channel costs its own fft, so the
  same 15 minute track takes 2.15 s against the mono downmix's 0.85 s, at
  11 MB.

- **Leq(m) is calibrated to the ISO 21727 reference**: three things put the
  measurement 2.6 to 3.0 dB above leqm-nrt, the implementation DCP-o-matic
  reports Leq(m) from. The weighting was normalized at 1 kHz where the
  ISO 21727 M table is normalized at 2 kHz (5.6 dB); the reference offset was
  105.0 dB from full-scale RMS where the calibration derives 108.010299957 dB
  from 85 dB SPL at -20 dBFS through the reference tone's peak (3.0103 dB); and
  the weighting was the ITU-R 468 rational curve, which is convex between the
  points the ISO table samples and so runs 0.2 to 0.5 dB hotter over most of
  the band, worth another 0.19 dB on a broadband programme. The weighting is
  now the ISO 21727 table read straight between its points, and both constants
  are the reference's. Against leqm-nrt built at the sha DCP-o-matic pins:
  80.355616 dB against 80.325927 on a 15 minute 5.1 track, 92.832184 against
  92.750967 on six tones. leqm-nrt's own filter is a 64 point interpolation, so
  raising it to 1024 points moves it to 86.737542 dB on a 30 second cut where
  postkit reads 86.738372. Every Leq(m) number a package was measured at before
  this reads 2.6 to 3.0 dB high.

- **CI runs every test**: ffmpeg 8.1 is installed on all three runners, from
  the BtbN static build on Linux and Windows and from conda-forge on macOS,
  where Homebrew's is built without libass or freetype and the burn-in tests
  need both. grok is built on Windows as well, and `setup-libmpv` puts libmpv
  on every runner so the `libmpv` feature builds everywhere and its tests run
  on Linux. A `Check test tools` step fails the job when ffmpeg, ffprobe,
  grk_compress or grk_decompress is missing.
  The tests no longer return early when one of those is absent, so a missing
  tool is a failure instead of a pass. `postkit::grok::find_grk_compress` and
  the new `find_grk_decompress` scan PATH themselves rather than spawning
  `which`, which the Windows runner has no usable copy of.

- **The xmlsec1 tests run on the 1.2 and 1.3 series alike**: xmlsec 1.3 made
  the key search strict, so `--sign` stopped matching a `--privkey-pem` key
  against a template whose KeyInfo names a certificate, and `--verify` stopped
  building a chain out of the sibling X509Data elements a DCP signature puts
  the intermediate in. Every xmlsec1 call now goes through one
  `xmldsig::xmlsec1_cli`, which reads `xmlsec1 --help-all` once and adds
  `--lax-key-search` and `--verbose` where the tool has them, and takes the
  chain between the document's signer and the trusted root as an explicit
  `--untrusted-pem` list. Handing 1.3 a certificate that is not in the
  document's chain makes its key search give up, so the self-signed case passes
  none. Every assertion on an xmlsec1 or ffmpeg exit status now carries that
  run's stdout and stderr, which is what `--verbose` restores on 1.3.

- **No test skips over a missing tool or fixture**: `Check test tools` also
  demands xmllint and xmlsec1 on all three runners, which the Windows job gets
  from vcpkg's `libxml2[tools]` and `xmlsec[tools]` and macOS from brew, and
  the Linux job installs `fonts-dejavu-core`. The schemas the packaging tests
  validate against live in `tests/fixtures/xsd` now, so `POSTKIT_DCP_XSD_DIR`,
  `POSTKIT_IMF_PKL_XSD` and `IMFWIZARD_IMF_XSD_DIR` only redirect a test that
  already runs. The KDM schema test reads the DCP-o-matic fixtures unless
  `POSTKIT_SAMPLE_KDMS` names another directory, and the AssetUUID tests find
  asdcp-info in asdcplib-sys's own build output unless `POSTKIT_ASDCP_INFO`
  names one. The c14n cross-check against xmllint drops the carriage returns
  Windows adds instead of skipping there, and
  `required_extensions_fragment` binds the `ds` prefix that libdcp declares on
  the document root, which the extracted element otherwise used unbound. The
  font tests search each platform's font directories rather than
  `/usr/share/fonts` alone. `real_ecl_dcps_verify` reads the ECL set's signed
  CPLs and PKLs from `tests/fixtures/clairmeta-ecl`, so `POSTKIT_CLAIRMETA_DATA`
  only redirects it at a full ClairMeta_Data clone. One early return is left:
  an OpenSSL build that refuses RSA over SHA-1 cannot judge that document
  either way.

- **A picture wrap refuses a codestream the standard cannot carry**: `mxf_wrap`
  took any codestream for either standard, and the picture descriptor it opened
  asdcplib with left the JPEG2000 sub-descriptor zeroed, so a DCP's X'Y'Z'
  picture at Rsiz 0x0003 wrapped into an IMF track file and nothing in the stack
  said otherwise. That is what imfwizard shipped for two months. Three refusals
  now stand in both wrap paths, the batch `mxf_wrap` and the frame-at-a-time
  `IncrementalJ2kWrap`. A DCI cinema Rsiz into AS-02 is refused, because those
  samples are X'Y'Z' and an IMF reader will render them as RGB. An IMF Rsiz into
  AS-DCP is refused for the mirror reason. An AS-02 J2K wrap whose `hdr` is
  absent, or sets neither ColorPrimaries nor TransferCharacteristic, is refused,
  because ST 2067-21 signals the picture's colour on the RGBA essence descriptor
  and nothing else writes those two properties. Each profile refusal names the
  Rsiz it found. The descriptor now carries the real codestream header, parsed
  out of the first frame by asdcplib-rs `CodestreamHeader::parse`, so the
  sub-descriptor and the PictureEssenceCoding label the AS-02 writer derives from
  it describe the essence rather than zeroes. `rec709_sdr_picture_colour()` is
  the BT.709 primaries and transfer pair an SDR App 2E picture signals, for a
  caller with no mastering display to declare. imfwizard's `create` wraps X'Y'Z'
  cinema picture into AS-02 today, so it fails loud at the wrap until the slice
  that gives it an IMF encode lands.
- **`extract_frame` takes a content key, so encrypted DCP essence extracts**: it
  refused encrypted essence outright before, since it had nowhere to take a key.
  The signature gains `key: Option<[u8; 16]>` and both wizards' `frame-extract`
  gain `--key` (raw hex) and `--keys-json`. The profile that picks the decoder is
  now read from the decrypted codestream rather than the raw essence, because a
  frame read without its key is ciphertext and carries no readable header. A key
  handed to an input that is not JPEG 2000 MXF essence is refused rather than
  ignored, and one handed to unencrypted essence warns and goes unused. An
  encrypted codestream that is not DCI cinema is refused outright: grok would
  decode it but the DCDM transform does not fit its samples, and ffmpeg cannot
  decrypt it at all.
- **`j2k::J2kProfile` carries the Rsiz values a codestream actually holds**: it
  mapped Rsiz 1 to `Dci2k` and 2 to `Dci4k`, which are not cinema profiles, named
  Rsiz 3 and 4 (the plain 2K and 4K digital cinema profiles, and what every DCP
  and grok itself writes) `CinemaS2k` and `CinemaS4k` as though they were the
  scalable ones, and called Rsiz 5, scalable 2K, `Broadcast`. The variants are now
  `Cinema2k`, `Cinema4k`, `CinemaScalable2k`, `CinemaScalable4k`,
  `CinemaLongTermStorage`, `Broadcast` for 0x0100 to 0x03ff and `Imf` for 0x0400
  to 0x09ff, matching ISO/IEC 15444-1 Amd 1 and grok's own `GRK_PROFILE_*`. The
  Part 2 extension bit no longer hides a profile. `validate_dci_header` follows,
  so it no longer wraps Rsiz 1 or 2 essence into a DCP as though it were DCI; the
  profiles it accepts are unchanged otherwise. imfwizard's `check_j2k_dci` is the
  one caller outside postkit and accepts the same two profiles it did before, but
  names the rejected one correctly now.
- **`extract_frame` decodes DCP picture essence with grok**: the thumbnail path
  both wizards call, `dcpwizard frame-extract` and imfwizard's alike, ran ffmpeg
  over whatever it was given, and its `-ss` sits after `-i`, so a late frame
  decoded every frame before it. A picture MXF whose codestream declares a DCI
  cinema profile now goes through the DCP-native path. On a 2K 125 Mb/s DCP of
  120 frames, frame 119 fell from 13.64 s to 0.24 s and frame 0 from 2.12 s to
  0.23 s, and the time no longer grows with the frame number. Encrypted essence
  is refused by name rather than handed to ffmpeg, which cannot decrypt it and
  renders the ciphertext as a picture, so extracting one still needs
  `render_dcp_frame` and a key. Everything else still goes through ffmpeg. DCP
  essence comes out 8-bit sRGB where ffmpeg wrote 16-bit.
- **The DCP preview adapts no illuminant**: `XyzToSrgb` applied a Bradford
  adaptation from DCI white to D65 that the encode side never applied, so every
  DCP built from a Rec.709 or P3-D65 master previewed desaturated and faintly
  magenta. A DCDM stores absolute XYZ and does not record what its neutral is,
  and the encode leaves such a master's neutral at D65, as libdcp and
  DCP-o-matic do. The preview now renders that XYZ as measured, so it inverts
  the encode: Rec.709 in comes back as Rec.709 out within a code or two. A
  picture graded against DCI white renders green, which is what it measures.
  `XyzToIcc` adapts D65 to the D50 PCS for the same reason. Measured against the
  source frame of a 2K DCP, the preview went from 26.74 dB to 29.62 dB, ahead of
  ffmpeg's conversion on every channel where it had been behind on every one.
- `render_dcp_frame` writes a binary PPM itself rather than spawning ffmpeg for
  it, since a P6 file is the frame's own rgb24 bytes behind a short header. Every
  other format still goes through ffmpeg. The preview tests now need no external
  tool, which is what their docstring already claimed and what the CI runners,
  which carry no ffmpeg, required.
- **The DCP-native preview decodes with grok, not ffmpeg**: `render_dcp_frame`
  and `play_dcp` no longer pipe each codestream to an ffmpeg process. The frame's
  size comes from the decoder rather than from a second parse of the codestream
  header, and a codestream that is not one is refused by grok instead of by that
  parse. Decoding needs the `grok-ffi` feature now: without it `grok_decoder`
  refuses by name rather than falling back, because a decoder at a few frames a
  second reads as a hang. Both wizards already enable the feature, and dcpdoctor,
  which does not, never calls this path. The end-to-end preview test encodes its
  fixture in process with the same grok, so it needs no `opj_compress` and is no
  longer ignored, and it checks that a flat mid-grey field comes back flat and
  mid-range instead of checking that a file was written.
- `CompressParams.frame_rate: u16` is now `CompressParams.edit_rate:
  encode::FrameRate`. `encode_video_pipeline_resumable` converts blackdetect's
  and freezedetect's seconds to frame numbers with it, and the rounded rate put
  a 23.976 finding about a frame per thousand late: the end of a 25 second black
  head came back as frame 600, the first frame after it, instead of 599. grok is
  still given the whole rate, rounded from the rational in one place for both
  `cparams.framerate` and grk_compress's `-w`.

### Added

- `preview::resolve_picture_key(source, key_hex, keys_json)`, the content key
  from whichever source a caller was given, and
  `preview::picture_key_from_keys_json(source, keys_json)`, which matches the
  picture's own asset UUID rather than taking the first image key in the file, so
  it picks the right one for a package carrying a picture asset per reel.
  `ResolvedPicture` carries that `asset_uuid`.
- `j2k::J2kProfile::is_dci_cinema`, whether a profile is a digital cinema one and
  so carries X'Y'Z' samples rather than the RGB or YCbCr an IMF or broadcast
  codestream holds. `extract_frame` routes on it.
- `grok_decoder`: in-process JPEG 2000 decoding through the grok FFI. Bytes in,
  planar samples out, so nothing is written to disk and no process is spawned.
  `decode(codestream, reduce)` discards `reduce` highest resolution levels and
  `DecodedFrame::to_xyz12le` packs the samples into the layout the colour
  transforms read. Measured on 2048x1080 frames at 125 Mb/s: 68 ms a frame at
  full resolution against ffmpeg's 302, 19 ms at `reduce` 1 and 5 ms at `reduce`
  2. grok returns 16-bit samples for a 12-bit codestream, not the 32-bit its
  struct name suggests, and rows carry a stride that need not equal the width, so
  both are read from the component rather than assumed.
- `picture_findings::detect_in_essence(essence, fps, frame_count)`, the same two
  detectors over finished picture essence rather than over a decode that is on
  its way to the encoder. ffmpeg reads the whole file, so the frame numbers are
  the essence's own, and a file it cannot decode comes back as an error naming
  the reason instead of as empty findings. Encrypted essence is the caller's to
  refuse, since ffmpeg cannot decrypt AS-DCP. The thresholds now live in one
  `detection_filters`, which the encode's split branch shares.
- `burnin::BurninOptions.video_codec` and `.video_crf`, passed as ffmpeg's
  `-c:v` and `-crf`, so a burnt copy names its encoder and quality instead of
  taking whatever ffmpeg guesses from the output file name.
  `video_codec: "libx264"` with `video_crf: Some(0)` writes a lossless copy. The
  command line is built by `ffmpeg_args`, which a test reads without encoding.
- `subtitle_formats::bidi::has_rtl`, which answers whether text holds a
  right-to-left run and so needs `to_visual`. The bidi algorithm decides, so
  every RTL script counts and not only the six code-point ranges dcpwizard's
  `--subtitle-rtl auto` used to test.
- `gui_job_queue`: the queue of builds a wizard GUI runs, with its on-disk
  record, held once instead of a copy in each wizard. `GuiJobQueue<C>` is
  generic over the wizard's job config, which implements `GuiJob` for the id,
  title and output_dir the queue reads and the serde bounds the file needs.
  Alongside it `StoredJob<C>`, `StoredJobState`, `LoadedJobs<C>`, `record`,
  `load`, `JobInfo`, `INTERRUPTED_MESSAGE`, and `jobs_path(environment_variable,
  data_dir)`, which takes both from the wizard because postkit does not know
  either wizard's name. No tauri dependency: the wizards keep their
  `#[tauri::command]` wrappers and call these methods.

- `quality_psnr` on `EncodeRunOptions`, `StreamEncodeOptions` and
  `CompressParams`: a PSNR target in dB that grok allocates layers by instead of
  the compression ratio. grok holds to `max_cs_size` under rate allocation but
  ignores it under quality allocation, so a frame whose quality-allocated
  codestream exceeds `codestream_byte_cap` is compressed again by rate at
  `raw_frame_bytes / cap`, inside the encoder thread, before the writer sees it.
  The writer's own size check is unchanged and still fails the run on anything
  over the cap. `encode_parallel` passes `-q` instead of `-r` to grk_compress.
  `stream_encode_subprocess` refuses a PSNR target the way it refuses a byte
  cap: its cinema profile hands grk_compress a frame rate rather than a layer
  allocation.

- `picture_findings::PictureFindings` on `encode::EncodeResult`,
  `pipeline::EncodeResult` and `grok_encoder::PipelineResult`: the black and
  frozen runs ffmpeg's `blackdetect` and `freezedetect` saw while the source
  decoded, as inclusive output frame numbers at the encode's `fps`. Every encode
  path that decodes through ffmpeg reports them, `encode_video_pipeline` and
  `encode_video_pipeline_resumable` included, which is the route dcpwizard's
  `create` takes. A pipeline handed frames by its caller reports nothing: the
  caller's own decode is where the filters run. Both filters sit on a `split`
  branch of the decode chain, because neither accepts rgb48be and putting them
  in the main chain makes ffmpeg round trip every frame through yuv444p16le on
  its way to the compressor. The thresholds are ffmpeg's own defaults: 2 seconds
  minimum for each filter and a 0.10 black pixel threshold. `freezedetect`
  prints no `freeze_end` for a run that reaches the last frame, so the decoded
  frame count closes that one. A J2K sequence and an image sequence
  `grk_compress` reads for itself also report nothing, since neither decodes
  through ffmpeg.
  `PictureFindings::describe` turns them into one log line per run, of the form
  `black picture from 00:00:00:00 to 00:00:02:23 (frames 0 to 71)`, timecoded at
  the encode's frame rate rounded to whole frames per second.

- `ColourSpace::LogC` transforms in `DcdmTransform` instead of being refused, so
  an ARRI LogC3 master encodes through the same per-frame path P3 and Rec.2020
  use. Code values decode with ARRI's LogC3 curve for EI 800 and matrix through
  ALEXA Wide Gamut RGB (D65) into X'Y'Z'. The curve reaches well past 1.0 scene
  linear and everything above that clips to white, the same clip libdcp's S-Log3
  path applies, so no tone mapping happens here. `create_dcdm` accepts `logc`,
  `logc3` and `arrilogc` as source space names. `Aces` and `AcesCg` are still
  refused.

- `probe::VideoInfo`, `upmix::Upmixer`, `subtitle_raster::BurnEffect`,
  `subtitle_raster::BurnStyleOverrides` and `subtitle_formats::Rgba` derive
  `Serialize` and `Deserialize`, so a consumer storing them no longer needs a
  `#[serde(remote)]` mirror. Field and variant names are unchanged, so the wire
  format matches what those mirrors wrote.

- `encode::FrameRange` with `EncodeRunOptions.frame_range` and
  `StreamEncodeOptions.frame_range`: encode one window of a source instead of
  all of it, so a wizard trimming five minutes out of a two hour source no
  longer compresses the two hours and relinks the codestreams it kept. The
  window counts output frames at the target `fps`, after the fps filter or the
  read-rate override, numbered from zero, and its codestreams are numbered from
  zero. A stream decode reaches it as `trim`/`setpts` right after the `fps`
  filter plus `-frames:v`, so ffmpeg stops at the window's end. An image
  sequence gets only the window's stills, in the concat list or handed to
  `grk_compress`. A window running past the source fails before ffmpeg starts,
  and a J2K sequence refuses one, since it is never encoded here.

- `grok_encoder::encode_video_pipeline_resumable` takes the same
  `Option<FrameRange>`, for the callers that encode through it rather than
  through the pipeline. The window is trimmed after the caller's `video_filter`,
  so a fade keeps the timing a full encode would have given it, and `-frames:v`
  stops the decode at the window's end. With a window, `total_frames` is the
  window's length, the codestreams are numbered from zero, and a `resume` counts
  inside the window. The window is checked against an ffprobe frame count, which
  only runs when a window is asked for.

- `picture_processing` grew the crop resolution both wizards each carried:
  `require_one_crop_decider`, `fill_crop` (with the quarter-turn aspect swap),
  `detect_crop` (auto-crop through a video or an image-sequence concat list,
  refusing an out-of-range threshold and an all-black source), and the
  `parse_rotation`/`parse_flip` spellings, which now accept the union of what
  the two wizards each accepted.

- `free_space::available_bytes`/`volume_bytes`: what is free on the filesystem
  holding a path, statvfs on unix and GetDiskFreeSpaceExW on windows. Moved up
  from dcpwizard; imfwizard read the same numbers through the fs4 crate.

- `fs::write_atomic`: temp file in the same directory, then rename, creating
  parents as needed. `package_edit` used a private rename-based copy of this and
  dcpwizard carried another.

- `certificate::cert_info_from_file`/`cert_info_from_pem`/`der_base64_to_pem`:
  parsing untrusted certificates into `CertInfo` with a real error instead of
  the empty-thumbprint default, moved up from dcpwizard's kdm store.

- `still`: a single image held for a duration, encoded once and hard-linked into
  a directory of J2K frames, with a burnt-in subtitle breaking the repeat only
  where the cues change. Moved up from the two wizards, which had drifted apart:
  colour reaches it as what the encoder takes, `apply_xyz_transform` plus an
  optional `DcdmTransform`, so both wizards' routes fit. `is_still_image`,
  `STILL_EXTENSIONS` and `HELD_PICTURE_DIR` come with it.

- `pipeline::run_encode_and_wrap_picture`: encode a picture track and wrap its MXF
  at the same time, instead of wrapping once the encode is done. The encoder's
  writer thread hands each codestream to `mxf_wrap::OverlappedJ2kWrap` after it is
  on disk, a reorder buffer there releases them in index order, and asdcplib
  writes them as they come, so the wrap no longer waits for the last frame and no
  longer reads every codestream back into memory (a 2000-frame feature was ~2.6 GB
  of that). The J2K directory is written and left behind exactly as before, and
  the MXF carries the same essence the sequential wrap does, frame for frame. The
  pieces are usable on their own: `mxf_wrap::IncrementalJ2kWrap` takes one
  codestream at a time and `grok_encoder::encode_pipeline_with_mxf_feed` /
  `encode::stream_encode_inprocess_with_mxf_feed` are the existing encoders with
  the feed attached. A cancel or a failure of either side deletes the
  part-written MXF, which asdcplib cannot read without its footer, and leaves the
  codestreams that finished. Inputs that never hand postkit a codestream, a J2K
  sequence or an image sequence grk_compress reads for itself, are refused rather
  than wrapped empty; stereoscopic and sound wraps are untouched.

- `package_edit::edit_package`: retitle or re-annotate a package that is already
  written, a DCP or an IMP, without re-wrapping essence. It gives the CPL a new
  composition id, rewrites the title / annotation / content kind / issuer asked
  for, and repoints the PKL entry (id, new hash and size) and the ASSETMAP entry
  (id and Path) at the rewritten CPL. Essence files keep their asset ids and
  their bytes. The two formats differ only in a `CplVocabulary`: ST 429-7 names
  the title `ContentTitleText` and the annotation `AnnotationText` and may carry
  a ST 429-16 `meta:FullContentTitleText` alongside, ST 2067-3 names them
  `ContentTitle` and `Annotation` and has no metadata title. An annotation the
  CPL lacks is inserted where both standards place it, between the composition
  Id and IssueDate, so a reel's or a segment's own annotation is never mistaken
  for the composition's. `normalized_content_kind` resolves an ISDCF
  abbreviation (FTR, TLR, ...) for either format. An encrypted package is
  refused: a KDM authorises its keys for one named composition id, and a
  metadata edit mints a new one. A signed document is rewritten unsigned and
  named in `unsigned_documents`. Documents are found by root element rather than
  by file name, so an Interop `ASSETMAP` with no extension resolves. Setting a
  field the CPL does not carry is an error rather than a silent no-op.
- `tms` (feature `tms`, off by default): push a written package to a theatre
  management system over ftp or sftp, moved out of dcpwizard so imfwizard can
  deliver an IMP the same way. `TmsConfig` carries DCP-o-matic's
  `tms_protocol`/`tms_ip`/`tms_path`/`tms_user`/`tms_password` keys, deserializes
  from the app's config file, redacts the password in Debug, and `validate`
  refuses one naming no server or no login; `upload_package` puts every file under
  the package directory into `<path>/<package dir name>/`, creating each remote
  directory before the files that go in it and stopping at the first failure
  naming the file and the remote path it was going to. One `TmsTransport` trait
  (`ensure_dir`, `put_file`) covers both protocols, with an ssh2/libssh2
  implementation, a suppaftp one, and a fake the layout tests drive, so no test
  touches a network. sftp checks the host key against `~/.ssh/known_hosts` and
  refuses an unknown or changed key, printing the SHA256 fingerprint and the
  `ssh-keyscan` line that would record it; ftp warns that the login and the
  package cross the network in the clear. The feature is off by default because
  ssh2 links libssh2 and openssl, which dcpdoctor's wasm build cannot have.
  Reading the config file stays with the app: the path carries the app's name,
  and a `toml` dependency here would put winnow's `AsRef` impls in front of every
  crate that links postkit, which stops dcpdoctor's schema reader compiling.
- `xmldsig::strip_signature` drops a document's ds:Signature and the Signer
  beside it, whatever namespace prefix they carry, reporting whether the
  document was signed. Anything that rewrites a signed document needs it: a
  signature left over edited bytes reads as tampering.
- `cpl_xml::replace_tag`, `write_tag` that returns None when the element is
  absent, so a caller can tell a rewritten document from an untouched one.
- `composition_timeline::mpv_source`: a package directory to the one mpv source
  that plays its whole composition, `None` when nothing there resolves.
  `assetmap::parse_ordered` gives the same pairs as `parse` in document order,
  which is what makes the choice between several CPLs deterministic. It returns
  a `CompositionSource` carrying the `uri` and the composition `title`. Each
  reel plays only the span its CPL states: an `EntryPoint` or a `Duration`
  shorter than the file's `IntrinsicDuration` becomes the EDL segment's
  `,start,length` in seconds, converted with that segment's own `EditRate` (an
  IMF resource without one falls back to the composition's). A trimmed segment
  whose edit rate is missing plays whole rather than failing to resolve. Both
  `load_package_dir` callers force the title into mpv's `force-media-title`, and
  their `get_metadata` reads `media-title`, so the transport bar names the
  composition instead of the last reel's file. `load_file` and a package that
  resolves without a title clear the forced title.
- Encode progress carries where the time inside an encode went:
  `StreamProgress`, `PipelineProgress` and `grok_encoder::EncodeProgress` gain
  `decode_wait_secs`, `prepare_secs`, `encode_secs` and `write_secs`, all
  cumulative over the run. Preparation and compression are summed over the
  encoder threads, so those two can each exceed `elapsed_secs`.
  `PipelineProgress::phase_breakdown()` renders them as one line, `decoder wait
  12s, frame prep 30s, j2k 4m10s, write 8s`, in the shape the wizards print
  their `[TIMING]` lines in. The in-process encoder fills in all four;
  the subprocess encoder fills in the decoder wait and the whole grk_compress
  run, and leaves preparation and write at zero, since it prepares nothing and
  the child writes the codestream itself. `grok_encoder::encode_pipeline` takes
  the `PhaseClocks` its producer adds the decoder wait to.
- `StreamEncodeOptions.read_source_at` and `EncodeRunOptions.read_source_at`:
  read the source as if it ran at this rate, ignoring its own timestamps. It
  reaches ffmpeg as an input `-r` before `-i`, which regenerates constant-rate
  timestamps, so the `fps` filter of the same rate passes every frame through
  untouched. This is how a 23.976 source becomes a 24 fps DCP by playing 0.1%
  faster instead of having one frame in 1001 duplicated, and the sound needs the
  matching 1000/1001 pull-up. Video only: an image sequence carries its rate in
  the concat list and is refused.
- `MxfWrapOptions.timed_text_duration_frames`: the essence duration a timed-text
  wrap writes, in frames, for a caller that knows how long the asset has to be.
  A reel of a subtitled composition needs a subtitle asset spanning the whole
  reel even where no cue falls inside it, so a document with no cue timing now
  wraps when the duration is given. A cue ending past it is refused, with both
  frame counts in the message. Unset keeps the cue-derived duration.
- `colour::DcdmTransform`: the DCDM encode transform for one source colour
  space, built once and applied per frame (`pixel`, `frame_rgb48le`,
  `frame_rgb48be_inplace`). It covers Rec.709, P3, Rec.2020 and X'Y'Z', and
  refuses ACES, ACEScg and LogC, which need a LUT rather than a matrix.
  `create_dcdm` and `rgb_to_xyz_inplace` both run through it, so the file
  pipeline and the in-memory path are one transform.
- `subtitle_raster::find_system_sans_font`: a sans-serif font file off the same
  fontdb scan the burn path shapes with, preferring Liberation Sans, then DejaVu
  Sans, Arial, Helvetica Neue, Helvetica, Segoe UI, Noto Sans, then whatever the
  generic sans-serif resolves to, then any regular face calling itself sans, then
  any face at all. Only a whole font file
  on disk qualifies, because the subsetter reads the first face of the bytes it
  is handed. A packager uses it to embed a font when the caller named none.
- `subtitle_raster`: a text rasteriser and frame compositor for burnt-in
  subtitles. `SubtitleRasterizer` shapes `StyledCue`s with cosmic-text (system
  fonts through fontdb, or a supplied .ttf/.otf) and rasterises them to
  positioned RGBA bitmaps, honouring per-run bold/italic/underline/colour and
  per-cue align/valign/vposition; bitmap cues composite their PNG directly.
  `composite_rgb48` alpha-blends those onto a packed rgb48 frame. Neither knows
  about the encoder, so a preview can reuse both.
- `SubtitleBurn` and `CompressParams.source_preparation`: subtitles composited
  into every decoded frame during the encode, so burning costs no second
  generation. The burn always lands before any colour conversion, this crate's
  own or the compressor's, because text is authored in display RGB.
  `SourcePreparation` replaces `CompressParams.source_transform` and carries
  both per-frame steps, so the order cannot be asked for the other way round.
  `SubtitleBurn::active_cues` names the cues on a frame, which is how a held
  still encodes once per cue change instead of once per frame.
- An image sequence reaches the per-frame encode path through ffmpeg's concat
  demuxer when a burn is set (`DecodeSource::ImageList`,
  `write_image_concat_list`), so TIFF, DPX, EXR and PNG sequences burn the same
  way a video does. Without a burn they still go straight to `grk_compress`.
- `SourceColour::DisplayRgbIn(space)` and `CompressParams.source_preparation`: a
  P3 or Rec.2020 video source is converted to X'Y'Z' on the encoder threads,
  with grok's own transform off, so those sources encode correctly instead of
  being refused. Image sequences, J2K input and the subprocess encoder refuse
  the variant, naming why.
- `encode_video_pipeline_resumable` takes an optional ffmpeg `-vf` chain, so a
  caller can fade the picture while it decodes rather than in a second pass.
- `DcpCpl::annotation_text` and per-reel `picture_hash` / `sound_hash`, so a
  generated CPL can carry the `AnnotationText` Bv2.1 requires and the `<Hash>`
  some servers check instead of the PKL's. Both are schema-validated in place.
- Forensic marking flags: `KdmConfig` and `RewrapConfig` can disable picture
  marking, audio marking, or audio marking above a given channel, writing the
  ST 430-1 `ForensicMarkFlagList`. Marking stays on by default, and the element
  is absent then.
- `classify_kdm_window` reports whether a KDM validity window sits within,
  overlaps or falls outside a recipient certificate's own validity.
- The KDM vocabulary is public, so a command line no longer keeps its own copy:
  `KdmFormulation::ALL`, `lists_supplied_devices` and `device_list_counterpart`;
  `FromStr`, `Display` and `ALL` on `KdmFormat`; `forensic_mark_flag_uris`,
  which renders a marking pair to the ST 430-1 Annex C URIs a KDM carries; and
  the `ContentAuthenticator`, `CertificateThumbprint`, `ForensicMarkFlagList`
  and `ForensicMarkFlag` element names.
- `wav_io::read_interleaved_exact` and `write_interleaved_exact`, which carry
  interleaved samples in the file's own type through the new `Samples` enum, so a
  read and write back is byte-identical at every depth. The normalised f32 pair
  cannot be: 32 significant bits do not fit an f32 mantissa, so 32-bit int PCM
  loses its low bits through any read-modify-write. Anything that only moves
  samples around, an audio delay or a trim, wants the exact pair.

- `MpvRenderPlayer::set_osd_overlay(id, Option<OsdAssOverlay>)`: draw ASS over the
  video through mpv's `osd-overlay` command, or take that overlay away with None.
  `OsdAssOverlay` carries the events, one dialogue event per line, and the
  PlayResX / PlayResY the coordinates are in. ASS drawing commands make this a
  vector overlay, which is what QC guides (safe area, aspect masks, a crop
  rectangle) want: it is composited by the OSD renderer rather than by a video
  filter, so no frame passes through the CPU for it and a change is not a filter
  reconfiguration. mpv stretches the PlayRes canvas over the whole rendered
  surface, letterbox bars included, so a caller drawing onto the picture places it
  there itself from `osd-dimensions`.

### Fixed

- A signed document carrying an XML comment now verifies with xmlsec1. The
  whole-document signer digested `URI=""` with comments kept, because that is
  what the `#WithComments` canonicalization it declares says, but XML-DSig
  dereferences `URI=""` and a barename `URI="#id"` to a node-set with the
  comments already removed, so xmlsec1 digests comment-free bytes whichever
  inclusive c14n the reference declares. Every CPL, PKL and KDM postkit signed
  with a comment anywhere in it failed `xmlsec1 --verify` with a digest
  mismatch. Both reference paths now canonicalize without comments, and the
  with-comments mode is left where it does apply, on SignedInfo. A comment added
  to a signed document no longer breaks the signature, which is what every other
  verifier already accepted.

- The `URI=""` digest covers the whole document node, not just the root element
  subtree: the processing instructions outside the root element are digested
  too, with the line feed C14N 1.0 puts after one that precedes the root element
  and before one that follows it. Editing an `<?xml-stylesheet?>` above the root
  used to leave the signature valid here while xmlsec1 rejected the document.
  `c14n_document_reference` is the single entry point the signer and the
  verifier both compute those bytes with.

- `encode_parallel` honours the job's compression ratio instead of a hardcoded
  10:1, so a plain still-sequence encode follows the bitrate setting like every
  other input, and it holds each finished frame to the `codestream_byte_cap` so
  an over-cap still fails at that frame rather than at the post-encode sweep.
  At 10:1 a 4K still sequence encoded near 760 Mb/s and every frame failed the
  cap at the end of the run.

- A `codestream_byte_cap` stops the encode at the first frame over it. The cap
  was a sweep of the finished J2K directory, so a bitrate set too high encoded
  every frame before the run failed: a 1443-frame job learned at the end that
  frame 279 was 1302215 bytes against the 1302083 byte cap. The in-process
  writer now sizes each codestream as it lands and fails there with the same
  refusal, which stops the encoder threads and the decode instead of letting
  them run out the sequence. `StreamEncodeOptions` carries the cap;
  `stream_encode_subprocess` refuses one, because grk_compress writes those
  codestreams itself. The sweep stays for the two inputs postkit never
  compresses, a J2K sequence and an image sequence handed straight to
  grk_compress.

- The in-process encoder no longer hangs when a frame fails. The queue's
  producer blocks while the queue is full, and every encoder thread stops on the
  first error, so nothing was left to drain it. Recording the error now closes
  the queue too, which is what releases the producer.

- `MpvRenderPlayer::render_opengl` no longer waits for each frame's display
  time. mpv's render call blocks until the frame is due, by default with 50ms
  of `video-timing-offset` headroom, and the app renders on its main thread, so
  playing video parked that thread for most of every frame period and the whole
  UI starved until playback paused. The render returns immediately now and
  `video-timing-offset` is zero, so mpv times frames for immediate display and
  the app's own vsync paces the presentation.

- The in-process encoder's work queue is FIFO. It was a stack, so while the
  decoder kept it full the frame at the bottom was never picked up until the
  decode ended. The sequential wrap never noticed, codestream files are named by
  index, but an overlapped wrap holds every frame after the stuck one in its
  reorder buffer and fails once that passes the buffer's capacity.

- `metadata_edit::write_metadata` writes an IMF composition's annotation into
  `Annotation`, the element ST 2067-3 declares, instead of the ST 429-7
  `AnnotationText` it wrote for both formats. On an IMF CPL the old element is
  absent, so the annotation was silently dropped. Which element to write now
  comes out of `package_edit`'s `CplVocabulary`, so the two modules cannot
  disagree about it. DCP output is unchanged.

- Previewing a package plays the whole composition. `MpvPlayer::load_package_dir`
  and `MpvRenderPlayer::load_package_dir` picked one picture MXF by filename
  ("pic") or by size, so a three-reel DCP played as whichever single reel the
  guess landed on. Both now resolve ASSETMAP → CPL → each reel's MainPicture and
  hand mpv one `edl://` virtual timeline, which makes the reported duration the
  composition total and lets a seek cross a reel boundary. An IMF CPL resolves
  the same way through its MainImageSequence resource TrackFileIds. A package
  with one picture asset loads as the plain path it always did, and a package
  with no ASSETMAP, no CPL or no picture asset falls back to the old guess.

- `accessibility`: the closed-caption probe recognises the ST 429-12 `ClosedCaption` reel element (the name the schema declares, which libdcp and dcpwizard write) as well as the older `MainClosedCaption`.

- `xmldsig` verification canonicalizes under the algorithm each signature
  declares. It always kept comments, so a validly signed document carrying an
  XML comment in the signed region, which the ISDCF reference DCPs and
  orca_wrapping both emit, failed its digest check and looked tampered with. The
  plain C14N URI omits comments, `#WithComments` keeps them, a `ds:Reference`
  declaring no c14n transform gets the no-comments default every verifier
  computes for it, and exclusive c14n is now an error naming the algorithm
  instead of a digest over the wrong bytes. `sign_enveloped` digests its
  references under that same default, so its output is unchanged unless a
  referenced element contains a comment; `sign_document_enveloped` still
  declares and uses `#WithComments`, where a comment added after signing breaks
  the signature.

### Changed

- `encode_parallel` takes the image files to compress rather than a directory to
  list, so the caller picks the frames and a window is fewer of them. Callers
  list the sequence with `find_source_frames` first.
- `encode_video_pipeline_resumable` takes a `frame_range` after `video_filter`.
  A caller encoding the whole source passes `None`.
- The DCDM Rec.709 matrix is the sRGB/D65 one grok and libdcp use, where
  `create_dcdm` had a BT.709-derived variant differing in the fourth decimal.
  Blue moves by up to 5 code values at 16 bits, under one at 12.
- `rgb_to_xyz_inplace` gamma-encodes each value directly instead of through a
  16-bit quantised output table, which was coarse near black.
- Burn-in applies `font_size`, `font_colour` and `position` to subtitles, as ASS
  style overrides on the `subtitles` filter. The three options reached the text
  watermark path only, so `--font-size` did nothing on the path the command is
  named after. Each one is left to the subtitle file when it is zero or empty,
  and `font_colour` must be RRGGBB hex there.
- Burn-in escapes what it puts in an ffmpeg filtergraph, so a subtitle path or a
  watermark text holding `:`, `,`, `'`, `[`, `]` or `\` no longer breaks ffmpeg's
  filter parser or silently truncates.
- Burn-in refuses a subtitle XML input before it runs ffmpeg, naming SRT as the
  remedy. ffmpeg has no reader for SMPTE ST 428-7 (DCST) or Interop subtitle XML,
  so it died inside ffmpeg with a message about the filter chain.
- Timed text and Atmos wraps honour `MxfWrapOptions.encryption`, so a DCP built
  with encryption no longer ships cleartext subtitles and Atmos beside encrypted
  picture and sound. Both carry the caller's KeyId and an HMAC, as picture and
  sound already did.
- `KdmFormat` and `KdmFormulation` parse case-insensitively, so a command line
  may spell them `SMPTE` or `DCI-Any`. An empty value is still an error.
- `MxfEncryption` zeroes its content key on drop, as the keys recovered from a
  KDM already did, so wrap keys do not linger in freed memory.
- Generated certificates are DCI-conformant: every DN value is a
  PrintableString, every tier carries a dnQualifier holding the base64 SHA-1 of
  its public key, the leaf adds `keyEncipherment`, basicConstraints path lengths
  are 3 and 2, both key identifiers are written, and `generate_chain` puts the
  ST 430-2 role token in each CommonName. Regenerate any chain postkit produced
  earlier.
- `build_kdm` and `rewrap_dkdm` refuse a validity window the recipient
  certificate could never open, and one the signer chain does not fully cover.
- One certificate thumbprint everywhere: `CertInfo.thumbprint` and
  `TrustedDevice.thumbprint` carry the base64 ST 430-2 value a KDM lists, and
  existing trusted-device stores migrate themselves on first use.
- `KdmConfig.formulation` is a typed `KdmFormulation` that emits
  `ContentAuthenticator` for the dci formulations and rejects a device list its
  formulation would discard, instead of being read by nothing.
- Every tier of a generated chain is valid for 10 years, staggered by a day per
  tier as libdcp does so a parent outlives the child it issued, and any longer
  validity is refused: DCP-o-matic rejects a signer certificate spanning more
  than 15. Regenerate any chain postkit produced earlier.
- `X509SubjectName` and `X509IssuerName` are written in RFC 4514 order, most
  specific RDN first, which is what libdcp writes and what a projector matches a
  KDM recipient against. Reissue any KDM postkit produced earlier.
- `MpvRenderPlayer::init_opengl` sets `vd-lavc-dr=no`, turning libavcodec's direct
  rendering off. With it on, the decoder's buffers are allocated on the thread
  holding the render context, which mpv documents as deadlocking against
  `MPV_RENDER_PARAM_ADVANCED_CONTROL` (DOCS/client-api-changes.rst): a caller that
  waits on the core from its render thread never comes back, and the app is frozen
  for good. The copy direct rendering saves is not worth that. The software render
  context never had it.

### Removed

- `j2k::analyse_mxf_bitrate` and `j2k::analyse_as02_mxf_bitrate`. Their only
  consumer, dcpdoctor's `analyze_picture_bitrate`, now measures the frames
  through its own key-aware reader, which also opens the essence these two could
  not. `MxfBitrateStats` stays: it is the shape dcpdoctor reports.

### Subtitle MXFs written before this release reused the file id as the ResourceID

Rebuild any package carrying a subtitle or closed-caption track. The timed-text
wrap wrote the track file's own asset id as the descriptor AssetID, which
asdcplib writes as the ResourceID of the timed-text resource. ST 429-5 wants
that to be the id the document declares, and wants the track file, the document
and the resource to be three different things, so libdcp and dcpdoctor both
report the file id as reused. The wrap now reads the id out of the XML (DCST
`<Id>`, Interop `SubtitleID` as an element or a root attribute) and refuses an
AS-DCP document that declares none. An AS-02 (IMF) wrap keeps the file id there
when the TTML declares no id, since IMSC has no such element.

### Subtitle MXFs written before this release hid their fonts and images

Rebuild any package whose subtitles embed a font or an image. The timed-text
wrap wrote each resource into the file but never declared it in the header, and
a reader can only enumerate what the header declares, so the resource count came
back zero and reading one by its id failed. A player therefore could not find
the font a DCST asks for by `urn:uuid`, which defeated font subsetting entirely.
Subtitle MXFs with no embedded resource are byte-for-byte what they were.

AS-02 (IMF) timed text has the same defect and no fix available here, because
asdcplib exposes no AS-02 entry point that declares the resource list. That wrap
now refuses fonts and images rather than embedding one nothing can read.

## 0.6.0 - 2026-08-13

### Generated signer certificates were missing two required extensions

Regenerate any chain postkit produced earlier. Every leaf certificate came out
with no Basic Constraints and no Key Usage extension, which ST 430-2 requires,
so validators reject a package signed with one. rcgen writes no extensions at
all for `IsCa::NoCa`, and the leaf was the only certificate using it, so root
and intermediate were always correct and only the signer was affected.

### KDMs written before this release were schema-invalid

Regenerate any KDM postkit produced earlier. Four defects broke it against the
ST 430-1 schema, and each one on its own is enough for a conformant consumer to
reject the message.

- No `NonCriticalExtensions`. ST 430-3 requires the element after
  `RequiredExtensions` even when empty, and dcpdoctor's schema pass flagged
  every KDM for it. A whole-message schema test now covers the envelope, not
  only the `KDMRequiredExtensions` fragment.

- No `AuthorizedDeviceInfo` at all. ST 430-1 Annex B declares it with no
  `minOccurs`, so it is required, and postkit never wrote one.
- `Recipient/X509IssuerSerial` children were written unprefixed. The element is
  typed `ds:X509IssuerSerialType`, so `X509IssuerName` and `X509SerialNumber`
  belong in the xmldsig namespace.
- The ETM `Signer` carried a third `X509SubjectName` child. ST 430-3 types it as
  `ds:X509IssuerSerialType`, which permits issuer and serial only.

The `Recipient`'s own `X509SubjectName` was always correct and is unchanged. It
is a sibling of `X509IssuerSerial`, not a child of it.

### Certificates generated before this release fail DCI CTP 2.1.4

Regenerate them too. `generate_certificate` never set a serial number, so rcgen
fell back to 20 bytes of a public key hash. ST 430-2 5.2 requires an unsigned
integer of 64 bits or less, and CTP 2.1.4 fails anything larger. Serials are now
random 63-bit values.

### Added

- `KdmConfig.device_cert_files` and `RewrapConfig.device_cert_files` restrict a
  KDM to named playback devices by certificate thumbprint. Empty, the default,
  emits the DCI assume-trust thumbprint alone.
- `AccessibilityTrack::VisuallyImpairedText` for the ST 2067-2
  `VisuallyImpairedTextSequence`, separate from `AudioDescription` because it is
  text a renderer speaks rather than a narration channel carried as audio.

### Changed

- `AccessibilityTrack` is `#[non_exhaustive]`, so matches in other crates need a
  wildcard arm.
- `dci_max_bitrate_mbps(width)` is replaced by the constant
  `DCI_MAX_BITRATE_MBPS`, and the 4K limit drops from 500 Mb/s to 250. DCSS 4.3.3
  caps a 4K frame at the same 1,302,083 bytes as 24 fps 2K, and the 500 has no
  source in DCI, ST 429-4 or ST 429-2. A 4K package between 250 and 500 Mb/s that
  passed before is now reported over the limit.
- `analyse_bitrate` lost its `width` parameter, which fed only that branch.
