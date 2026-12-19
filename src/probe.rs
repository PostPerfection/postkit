use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::picture_processing::{PixelAspect, SourceRaster};
use crate::timecode::parse_frame_rate;

/// Video stream metadata from ffprobe.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VideoInfo {
    #[serde(default = "untagged")]
    pub codec_name: String,
    pub width: u32,
    pub height: u32,
    pub fps_num: u32,
    pub fps_den: u32,
    pub has_audio: bool,
    pub total_frames: u32,
    /// ffprobe's `pix_fmt`, e.g. "yuv422p10le".
    pub pix_fmt: String,
    /// ffprobe's `color_space`, e.g. "bt709".
    pub color_space: String,
    /// ffprobe's `color_range`, "pc" for full range and "tv" for studio range.
    pub color_range: String,
    #[serde(default = "untagged")]
    pub color_transfer: String,
    #[serde(default = "untagged")]
    pub color_primaries: String,
    #[serde(default)]
    pub bit_rate: Option<u64>,
    #[serde(default)]
    pub pixel_aspect: PixelAspect,
}

impl VideoInfo {
    pub fn raster(&self) -> SourceRaster {
        SourceRaster {
            width: self.width,
            height: self.height,
            pixel_aspect: self.pixel_aspect,
        }
    }

    pub fn pixel_format(&self) -> PixelFormatInfo {
        PixelFormatInfo {
            pix_fmt: self.pix_fmt.clone(),
            color_space: self.color_space.clone(),
            color_range: self.color_range.clone(),
            color_transfer: self.color_transfer.clone(),
            color_primaries: self.color_primaries.clone(),
        }
    }
}

/// What ffprobe prints for a field the stream carries no tag for.
const UNTAGGED: &str = "unknown";

fn untagged() -> String {
    UNTAGGED.to_string()
}

/// The pixel format and colour tags of a video stream, spelled the way ffprobe
/// prints them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PixelFormatInfo {
    pub pix_fmt: String,
    pub color_space: String,
    pub color_range: String,
    #[serde(default = "untagged")]
    pub color_transfer: String,
    #[serde(default = "untagged")]
    pub color_primaries: String,
}

impl Default for PixelFormatInfo {
    fn default() -> Self {
        Self {
            pix_fmt: untagged(),
            color_space: untagged(),
            color_range: untagged(),
            color_transfer: untagged(),
            color_primaries: untagged(),
        }
    }
}

const ALPHA_PIXEL_FORMAT_PREFIXES: [&str; 10] = [
    "yuva", "gbrap", "rgba", "bgra", "argb", "abgr", "ya", "ayuv", "vuya", "uyva",
];

impl PixelFormatInfo {
    pub fn has_alpha(&self) -> bool {
        self.pix_fmt == "pal8"
            || ALPHA_PIXEL_FORMAT_PREFIXES
                .iter()
                .any(|prefix| self.pix_fmt.starts_with(prefix))
    }
}

pub fn ffprobe_json(path: &Path, options: &[&str]) -> Result<serde_json::Value, String> {
    let output = std::process::Command::new("ffprobe")
        .args(["-v", "error"])
        .args(options)
        // ffprobe's csv and default output repeat a stream that a program or stream group lists
        .args(["-of", "json"])
        .arg(path)
        .output()
        .map_err(|e| format!("cannot run ffprobe: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "ffprobe could not inspect {}: {}",
            path.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    serde_json::from_slice(&output.stdout).map_err(|e| format!("ffprobe output is not json: {e}"))
}

pub fn ffprobe_text(section: &serde_json::Value, field: &str) -> Option<String> {
    let value = match &section[field] {
        serde_json::Value::String(text) => text.clone(),
        serde_json::Value::Number(number) => number.to_string(),
        _ => return None,
    };
    (value != "N/A").then_some(value)
}

pub fn ffprobe_number<T: std::str::FromStr>(section: &serde_json::Value, field: &str) -> Option<T> {
    ffprobe_text(section, field)?.parse().ok()
}

/// Read the first video stream's pixel format and colour tags. A file ffprobe
/// cannot read comes back with every field untagged.
pub fn probe_pixel_format(path: &Path) -> PixelFormatInfo {
    probe_pixel_format_with_demuxer(path, &[])
}

pub(crate) fn probe_pixel_format_with_demuxer(
    path: &Path,
    demuxer_args: &[&str],
) -> PixelFormatInfo {
    let options = [
        demuxer_args,
        &[
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=pix_fmt,color_space,color_range,color_transfer,color_primaries",
        ],
    ]
    .concat();
    let Ok(probed) = ffprobe_json(path, &options) else {
        return PixelFormatInfo::default();
    };
    let field = |name| ffprobe_text(&probed["streams"][0], name).unwrap_or_else(untagged);
    PixelFormatInfo {
        pix_fmt: field("pix_fmt"),
        color_space: field("color_space"),
        color_range: field("color_range"),
        color_transfer: field("color_transfer"),
        color_primaries: field("color_primaries"),
    }
}

/// Probe a video file using ffprobe to extract resolution and frame rate.
pub fn probe_video(path: &Path) -> Option<VideoInfo> {
    let probed = ffprobe_json(
        path,
        &[
            "-show_entries",
            "stream=codec_type,codec_name,bit_rate,r_frame_rate,width,height,sample_aspect_ratio",
        ],
    )
    .ok()?;
    let streams = probed["streams"].as_array()?;
    let first_of = |kind: &str| streams.iter().find(|stream| stream["codec_type"] == kind);
    let video = first_of("video")?;
    let stored = SourceRaster {
        width: ffprobe_number(video, "width")?,
        height: ffprobe_number(video, "height")?,
        pixel_aspect: ffprobe_text(video, "sample_aspect_ratio")
            .as_deref()
            .map_or(PixelAspect::SQUARE, parse_pixel_aspect),
    };
    let displayed = displayed_raster(path, &[], stored);
    let (fps_num, fps_den) = parse_frame_rate(&ffprobe_text(video, "r_frame_rate")?)?;

    let total_frames = frame_count(path, fps_num, fps_den);

    let pixel_format = probe_pixel_format(path);

    Some(VideoInfo {
        codec_name: ffprobe_text(video, "codec_name").unwrap_or_else(untagged),
        width: displayed.width,
        height: displayed.height,
        fps_num,
        fps_den,
        has_audio: first_of("audio").is_some(),
        total_frames,
        pix_fmt: pixel_format.pix_fmt,
        color_space: pixel_format.color_space,
        color_range: pixel_format.color_range,
        color_transfer: pixel_format.color_transfer,
        color_primaries: pixel_format.color_primaries,
        bit_rate: ffprobe_number(video, "bit_rate"),
        pixel_aspect: displayed.pixel_aspect,
    })
}

// ffprobe prints a sample aspect ratio as 64:45
pub fn parse_pixel_aspect(ratio: &str) -> PixelAspect {
    let parsed = ratio
        .split_once(':')
        .and_then(|(width, height)| Some((width.parse().ok()?, height.parse().ok()?)));
    match parsed {
        Some((width, height)) => PixelAspect::from_ratio(width, height),
        None => PixelAspect::SQUARE,
    }
}

const QUARTER_TURN_DEGREES: i64 = 90;
const HALF_TURN_DEGREES: i64 = 180;

// the stream side data ffmpeg's decode applies before any filter runs
#[derive(Default)]
pub(crate) struct DisplaySideData {
    pub crop_top: u32,
    pub crop_bottom: u32,
    pub crop_left: u32,
    pub crop_right: u32,
    pub rotation_degrees: i64,
}

impl DisplaySideData {
    // the container crop comes first, then a quarter turn swaps the axes
    pub(crate) fn applied_to(&self, stored: SourceRaster) -> SourceRaster {
        let cropped = SourceRaster {
            width: stored
                .width
                .saturating_sub(self.crop_left + self.crop_right),
            height: stored
                .height
                .saturating_sub(self.crop_top + self.crop_bottom),
            pixel_aspect: stored.pixel_aspect,
        };
        if self.rotation_degrees.rem_euclid(HALF_TURN_DEGREES) == QUARTER_TURN_DEGREES {
            return cropped.turned();
        }
        cropped
    }
}

// the raster ffmpeg's decode hands the filters: container crop removed, a quarter turn upright
pub(crate) fn displayed_raster(
    path: &Path,
    demuxer_args: &[&str],
    stored: SourceRaster,
) -> SourceRaster {
    let options = [
        demuxer_args,
        &[
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream_side_data=rotation,crop_top,crop_bottom,crop_left,crop_right",
        ],
    ]
    .concat();
    let Ok(probed) = ffprobe_json(path, &options) else {
        return stored;
    };
    let entries = probed["streams"][0]["side_data_list"].as_array();
    let entries = entries.map(Vec::as_slice).unwrap_or_default();
    let pixels = |field| {
        let mut values = entries
            .iter()
            .filter_map(|entry| ffprobe_number(entry, field));
        values.next().unwrap_or(0)
    };
    let mut rotations = entries
        .iter()
        .filter_map(|entry| ffprobe_number(entry, "rotation"));
    let side_data = DisplaySideData {
        crop_top: pixels("crop_top"),
        crop_bottom: pixels("crop_bottom"),
        crop_left: pixels("crop_left"),
        crop_right: pixels("crop_right"),
        rotation_degrees: rotations.next().unwrap_or(0),
    };
    side_data.applied_to(stored)
}

/// How many frames the video stream holds. ffprobe's `-count_frames` decodes
/// the whole file and takes as long as an encode of it, and `-count_packets`
/// counts packets an edit list trims away (an MP4 cut with `-t` carries 1508
/// packets for 1442 frames), so the count is the stream's own duration at its
/// frame rate, with the packet count as the fallback for a stream that
/// reports no duration.
fn frame_count(path: &Path, fps_num: u32, fps_den: u32) -> u32 {
    let duration =
        ffprobe_video_field(path, "duration", &[]).and_then(|value| value.parse::<f64>().ok());
    if let Some(duration) = duration {
        return frames_in(duration, fps_num, fps_den);
    }
    ffprobe_video_field(path, "nb_read_packets", &["-count_packets"])
        .and_then(|value| value.parse().ok())
        .unwrap_or(0)
}

/// Whole frames in `duration` seconds at `fps_num / fps_den`, rounded, since
/// a container duration carries the frame count with a timescale rounding.
pub(crate) fn frames_in(duration: f64, fps_num: u32, fps_den: u32) -> u32 {
    if fps_num == 0 || fps_den == 0 {
        return 0;
    }
    (duration * fps_num as f64 / fps_den as f64).round() as u32
}

pub(crate) fn ffprobe_video_field(path: &Path, field: &str, options: &[&str]) -> Option<String> {
    let entries = format!("stream={field}");
    let options = [
        options,
        &["-select_streams", "v:0", "-show_entries", &entries],
    ]
    .concat();
    ffprobe_text(&ffprobe_json(path, &options).ok()?["streams"][0], field)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "ffmpeg")]
    #[test]
    fn the_alpha_test_agrees_with_every_pixel_format_ffmpeg_knows() {
        use ffmpeg_next::ffi;
        let mut descriptor = unsafe { ffi::av_pix_fmt_desc_next(std::ptr::null()) };
        let mut checked = 0;
        while !descriptor.is_null() {
            let (name, flags) = unsafe {
                let name = std::ffi::CStr::from_ptr((*descriptor).name);
                (name.to_string_lossy().into_owned(), (*descriptor).flags)
            };
            let source = PixelFormatInfo {
                pix_fmt: name.clone(),
                ..PixelFormatInfo::default()
            };
            assert_eq!(
                source.has_alpha(),
                flags & ffi::AV_PIX_FMT_FLAG_ALPHA as u64 != 0,
                "{name}"
            );
            checked += 1;
            descriptor = unsafe { ffi::av_pix_fmt_desc_next(descriptor) };
        }
        assert!(checked > 100, "ffmpeg listed only {checked} pixel formats");
    }

    /// A clip ffmpeg encodes at `pixel_format`, tagged with `colour_args`.
    fn clip(
        dir: &Path,
        name: &str,
        pixel_format: &str,
        colour_args: &[&str],
    ) -> std::path::PathBuf {
        let path = dir.join(name);
        let made = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
            .arg("testsrc2=size=64x48:rate=24:duration=1")
            .args([
                "-frames:v",
                "4",
                "-c:v",
                "libx264",
                "-pix_fmt",
                pixel_format,
            ])
            .args(colour_args)
            .arg(&path)
            .output()
            .unwrap();
        assert!(
            made.status.success(),
            "fixture encode failed: {}",
            String::from_utf8_lossy(&made.stderr)
        );
        path
    }

    #[test]
    fn an_untagged_source_reports_its_pixel_format_and_unknown_colour() {
        let dir = tempfile::tempdir().unwrap();
        let info = probe_pixel_format(&clip(dir.path(), "untagged.mp4", "yuv420p", &[]));
        assert_eq!(info.pix_fmt, "yuv420p");
        assert_eq!(info.color_space, "unknown");
        assert_eq!(info.color_range, "unknown");
    }

    #[test]
    fn a_tagged_source_reports_the_tags_ffprobe_prints() {
        let dir = tempfile::tempdir().unwrap();
        let tagged = clip(
            dir.path(),
            "tagged.mp4",
            "yuv422p10le",
            &["-colorspace", "bt709", "-color_range", "pc"],
        );
        let info = probe_pixel_format(&tagged);
        assert_eq!(info.pix_fmt, "yuv422p10le");
        assert_eq!(info.color_space, "bt709");
        assert_eq!(info.color_range, "pc");
    }

    #[test]
    fn a_file_ffprobe_cannot_read_is_untagged() {
        let dir = tempfile::tempdir().unwrap();
        let not_a_video = dir.path().join("notes.txt");
        std::fs::write(&not_a_video, "no video here").unwrap();
        assert_eq!(probe_pixel_format(&not_a_video), PixelFormatInfo::default());
    }

    #[test]
    fn the_video_probe_carries_the_pixel_format_fields() {
        let dir = tempfile::tempdir().unwrap();
        let info = probe_video(&clip(dir.path(), "probe.mp4", "yuv420p", &[])).unwrap();
        assert_eq!((info.width, info.height), (64, 48));
        assert_eq!(info.pix_fmt, "yuv420p");
        assert_eq!(info.color_space, "unknown");
        assert_eq!(info.color_range, "unknown");
    }

    #[test]
    fn the_video_probe_reads_the_pixel_aspect_a_widescreen_clip_carries() {
        let dir = tempfile::tempdir().unwrap();
        let widescreen = clip(dir.path(), "wide.mp4", "yuv420p", &["-aspect", "16:9"]);
        let four_by_three = PixelAspect {
            width: 4,
            height: 3,
        };
        let info = probe_video(&widescreen).unwrap();
        assert_eq!((info.width, info.height), (64, 48));
        assert_eq!(info.pixel_aspect, four_by_three);
    }

    #[cfg(feature = "ffmpeg")]
    #[test]
    fn the_decoder_probe_reads_the_same_raster_as_the_video_probe() {
        let dir = tempfile::tempdir().unwrap();
        let widescreen = clip(dir.path(), "wide.mp4", "yuv420p", &["-aspect", "16:9"]);
        let info = probe_video(&widescreen).unwrap();
        let decoded =
            crate::ffmpeg_decode::probe(&widescreen, crate::encode::DecodeSource::Video, None)
                .unwrap();
        assert_eq!(decoded.raster, info.raster());
    }

    #[test]
    fn a_clip_without_an_aspect_has_square_pixels() {
        let dir = tempfile::tempdir().unwrap();
        let info = probe_video(&clip(dir.path(), "square.mp4", "yuv420p", &[])).unwrap();
        assert_eq!(info.pixel_aspect, PixelAspect::SQUARE);
    }

    fn remuxed(dir: &Path, source: &Path, name: &str, input_args: &[&str]) -> std::path::PathBuf {
        let path = dir.join(name);
        let made = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-y"])
            .args(input_args)
            .arg("-i")
            .arg(source)
            .args(["-c", "copy"])
            .arg(&path)
            .output()
            .unwrap();
        assert!(
            made.status.success(),
            "remux failed: {}",
            String::from_utf8_lossy(&made.stderr)
        );
        path
    }

    const BOX_HEADER_BYTES: usize = 8;
    // a sample description box carries a version, flags and an entry count
    const SAMPLE_DESCRIPTION_HEADER_BYTES: usize = BOX_HEADER_BYTES + 8;
    // the fixed fields of a visual sample entry before its child boxes
    const VISUAL_SAMPLE_ENTRY_HEADER_BYTES: usize = BOX_HEADER_BYTES + 78;

    fn box_in(data: &[u8], start: usize, end: usize, kind: &[u8; 4]) -> (usize, usize) {
        let mut at = start;
        while at < end {
            let size = u32::from_be_bytes(data[at..at + 4].try_into().unwrap()) as usize;
            if &data[at + 4..at + BOX_HEADER_BYTES] == kind {
                return (at, size);
            }
            at += size;
        }
        panic!("no {} box", String::from_utf8_lossy(kind));
    }

    // ffmpeg cannot write a container crop, so a clap box is spliced into the sample entry
    fn with_clean_aperture(source: &Path, cropped: &Path, aperture: (u32, u32)) {
        let mut data = std::fs::read(source).unwrap();
        let path: [(&[u8; 4], usize); 7] = [
            (b"moov", BOX_HEADER_BYTES),
            (b"trak", BOX_HEADER_BYTES),
            (b"mdia", BOX_HEADER_BYTES),
            (b"minf", BOX_HEADER_BYTES),
            (b"stbl", BOX_HEADER_BYTES),
            (b"stsd", SAMPLE_DESCRIPTION_HEADER_BYTES),
            (b"avc1", VISUAL_SAMPLE_ENTRY_HEADER_BYTES),
        ];
        let mut ancestors = Vec::new();
        let (mut start, mut end) = (0, data.len());
        for (kind, header) in path {
            let (at, size) = box_in(&data, start, end, kind);
            ancestors.push(at);
            (start, end) = (at + header, at + size);
        }
        let mut clap = Vec::new();
        let fields = [aperture.0, 1, aperture.1, 1, 0, 1, 0, 1];
        let clap_size = (BOX_HEADER_BYTES + 4 * fields.len()) as u32;
        clap.extend(clap_size.to_be_bytes());
        clap.extend(b"clap");
        for field in fields {
            clap.extend(field.to_be_bytes());
        }
        data.splice(end..end, clap);
        for at in ancestors {
            let size = u32::from_be_bytes(data[at..at + 4].try_into().unwrap()) + clap_size;
            data[at..at + 4].copy_from_slice(&size.to_be_bytes());
        }
        std::fs::write(cropped, data).unwrap();
    }

    #[test]
    fn a_quarter_turned_source_probes_at_the_raster_it_displays() {
        let dir = tempfile::tempdir().unwrap();
        let stored = clip(dir.path(), "stored.mp4", "yuv420p", &[]);
        let turned = remuxed(
            dir.path(),
            &stored,
            "turned.mp4",
            &["-display_rotation", "90"],
        );
        let info = probe_video(&turned).unwrap();
        assert_eq!((info.width, info.height), (48, 64));
        let half_turn = remuxed(
            dir.path(),
            &stored,
            "half.mp4",
            &["-display_rotation", "180"],
        );
        let info = probe_video(&half_turn).unwrap();
        assert_eq!((info.width, info.height), (64, 48));
    }

    #[test]
    fn a_container_crop_probes_at_the_cropped_raster_and_then_turns() {
        let dir = tempfile::tempdir().unwrap();
        let stored = clip(dir.path(), "stored.mp4", "yuv420p", &[]);
        let cropped = dir.path().join("cropped.mp4");
        with_clean_aperture(&stored, &cropped, (48, 40));
        let info = probe_video(&cropped).unwrap();
        assert_eq!((info.width, info.height), (48, 40));
        let turned = remuxed(
            dir.path(),
            &cropped,
            "turned.mp4",
            &["-display_rotation", "-90"],
        );
        let info = probe_video(&turned).unwrap();
        assert_eq!((info.width, info.height), (40, 48));
    }

    #[test]
    fn the_video_probe_names_the_codec() {
        let dir = tempfile::tempdir().unwrap();
        let info = probe_video(&clip(dir.path(), "codec.mp4", "yuv420p", &[])).unwrap();
        assert_eq!(info.codec_name, "h264");
    }

    #[test]
    fn a_transport_stream_probes_like_the_video_it_was_remuxed_from() {
        let dir = tempfile::tempdir().unwrap();
        let source = clip(dir.path(), "source.mp4", "yuv420p", &[]);
        let transport_stream = remuxed(dir.path(), &source, "source.ts", &[]);
        let info = probe_video(&transport_stream).unwrap();
        assert_eq!(info.codec_name, "h264");
        assert_eq!((info.width, info.height), (64, 48));
        assert_eq!((info.fps_num, info.fps_den), (24, 1));
        assert_eq!(info.total_frames, 4);
        assert_eq!(crate::preview::read_frame_rate(&transport_stream), 24.0);
    }

    #[test]
    fn a_saved_probe_without_a_codec_reads_back_as_unknown() {
        let saved = r#"{"width":64,"height":48,"fps_num":24,"fps_den":1,"has_audio":false,
            "total_frames":4,"pix_fmt":"yuv420p","color_space":"bt709","color_range":"tv"}"#;
        let info: VideoInfo = serde_json::from_str(saved).unwrap();
        assert_eq!(info.codec_name, "unknown");
    }

    #[test]
    fn the_frame_count_is_the_duration_at_the_frame_rate() {
        assert_eq!(frames_in(60.083008, 24, 1), 1442);
        assert_eq!(frames_in(888.0, 24, 1), 21312);
        assert_eq!(frames_in(60.0, 24000, 1001), 1439);
        assert_eq!(frames_in(5.0, 0, 1), 0);
    }

    #[test]
    fn the_video_probe_counts_the_frames_a_short_clip_holds() {
        let dir = tempfile::tempdir().unwrap();
        let info = probe_video(&clip(dir.path(), "count.mp4", "yuv420p", &[])).unwrap();
        assert_eq!(info.total_frames, 4);
    }
}
