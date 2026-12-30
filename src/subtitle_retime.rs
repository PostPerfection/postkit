//! Re-time subtitle files (TTML or SRT) from one framerate to another.

use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use quick_xml::events::Event;
use quick_xml::reader::Reader;
use thiserror::Error;

use crate::subtitle_formats::SubtitleError;
use crate::subtitle_formats::dcp::parse_dcp_subtitle;
use crate::subtitle_formats::text::decode_subtitle_text;
use crate::timecode::{seconds_to_timecode, timecode_to_seconds};

#[derive(Debug, Error)]
pub enum RetimeError {
    #[error("Input file not found: {0}")]
    NotFound(PathBuf),
    #[error("Invalid framerate")]
    InvalidFramerate,
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Subtitle(#[from] SubtitleError),
}

#[derive(Debug, Clone)]
pub struct RetimeOptions {
    pub input_file: PathBuf,
    pub output_file: PathBuf,
    pub source_fps_num: u32,
    pub source_fps_den: u32,
    pub target_fps_num: u32,
    pub target_fps_den: u32,
    /// true = stretch timing proportionally, false = snap to nearest frame
    pub stretch: bool,
}

#[derive(Debug, Clone)]
pub struct RetimeResult {
    pub output_file: PathBuf,
    pub entries_processed: u32,
    pub time_shift_ms: f64,
}

/// Latest subtitle end time in seconds, or None when the document has no parsable timing.
///
/// Reads DCP subtitle cue ends and TTML/IMSC `end` attributes.
pub fn subtitle_end_time_seconds(content: &str, fps: f64) -> Option<f64> {
    if root_is_dcp_subtitle(content) {
        let document = parse_dcp_subtitle(content, |name| Ok(PathBuf::from(name))).ok()?;
        let latest_end_ms = document.cues.iter().map(|cue| cue.end_ms).max()?;
        return (latest_end_ms > 0).then_some(latest_end_ms as f64 / MILLISECONDS_PER_SECOND);
    }

    let fps = if fps > 0.0 { fps } else { 24.0 };
    let mut latest: Option<f64> = None;

    let needle = "end=\"";
    let mut rest = content;
    while let Some(pos) = rest.find(needle) {
        // require an attribute boundary so "backend=" does not match "end="
        let at_boundary = rest[..pos]
            .chars()
            .next_back()
            .is_none_or(|c| c.is_whitespace());
        let val_start = pos + needle.len();
        let after = &rest[val_start..];
        let Some(val_end) = after.find('"') else {
            break;
        };
        if at_boundary {
            let t = timecode_to_seconds(&after[..val_end], fps);
            if t > 0.0 {
                latest = Some(latest.map_or(t, |m: f64| m.max(t)));
            }
        }
        rest = &after[val_end + 1..];
    }

    latest
}

pub fn subtitle_end_frame(content: &str, fps: f64) -> Option<u32> {
    // cue ends are rounded to a millisecond, which puts some up to 0.5 ms past their frame
    const MILLISECOND_ROUNDING_SECONDS: f64 = 0.0006;
    subtitle_end_time_seconds(content, fps)
        .map(|end_seconds| ((end_seconds - MILLISECOND_ROUNDING_SECONDS) * fps).ceil() as u32)
}

const MILLISECONDS_PER_SECOND: f64 = 1000.0;
const DCP_SUBTITLE_ROOTS: [&[u8]; 2] = [b"SubtitleReel", b"DCSubtitle"];

fn root_is_dcp_subtitle(content: &str) -> bool {
    let mut reader = Reader::from_str(content);
    loop {
        match reader.read_event() {
            Ok(Event::Start(element) | Event::Empty(element)) => {
                return DCP_SUBTITLE_ROOTS.contains(&element.local_name().as_ref());
            }
            Ok(Event::Eof) | Err(_) => return false,
            _ => {}
        }
    }
}

/// A single parsed SRT cue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SrtCue {
    pub index: u32,
    pub start_ms: u64,
    pub end_ms: u64,
    /// Cue text; multi-line cues keep their internal '\n'.
    pub text: String,
}

pub fn parse_srt(content: &str) -> Result<Vec<SrtCue>, SubtitleError> {
    let lines: Vec<&str> = content
        .lines()
        .map(|line| line.trim_start_matches('\u{feff}'))
        .collect();
    let mut cues = Vec::new();
    let mut at = 0;
    loop {
        while at < lines.len() && lines[at].trim().is_empty() {
            at += 1;
        }
        if at == lines.len() {
            return Ok(cues);
        }
        let first = lines[at].trim();
        let next_is_timing = lines.get(at + 1).is_some_and(|line| line.contains("-->"));
        let (index, timing_at) = if first.contains("-->") {
            (0, at)
        } else if let Ok(index) = first.parse::<u32>() {
            (index, at + 1)
        } else if next_is_timing {
            // srt players take any line above a timing line as the counter, and some editors write junk there
            (0, at + 1)
        } else {
            return Err(srt_error(
                at,
                format!("expected a cue number or a timing line, found \"{first}\""),
            ));
        };
        let timing = lines
            .get(timing_at)
            .map(|line| line.trim())
            .filter(|line| line.contains("-->"))
            .ok_or_else(|| srt_error(timing_at, "expected a timing line after the cue number"))?;
        let (start_ms, end_ms) =
            srt_timing(timing).map_err(|reason| srt_error(timing_at, reason))?;
        at = timing_at + 1;
        let mut text_lines = Vec::new();
        while at < lines.len() && !lines[at].trim().is_empty() {
            text_lines.push(lines[at].trim());
            at += 1;
        }
        cues.push(SrtCue {
            index,
            start_ms,
            end_ms,
            text: text_lines.join("\n"),
        });
    }
}

fn srt_error(line_index: usize, reason: impl std::fmt::Display) -> SubtitleError {
    SubtitleError::Parse(format!("SRT line {}: {reason}", line_index + 1))
}

fn srt_timing(line: &str) -> Result<(u64, u64), String> {
    let (start, rest) = line
        .split_once("-->")
        .ok_or_else(|| format!("\"{line}\" has no -->"))?;
    let start = start.trim();
    // some SRT writers put X1: Y1: display coordinates after the end time
    let end = rest
        .split_whitespace()
        .next()
        .ok_or_else(|| format!("\"{line}\" has no end time"))?;
    let start_ms = srt_timestamp_ms(start)?;
    let end_ms = srt_timestamp_ms(end)?;
    if end_ms < start_ms {
        return Err(format!(
            "the cue ends at {end}, before it starts at {start}"
        ));
    }
    Ok((start_ms, end_ms))
}

fn srt_timestamp_ms(text: &str) -> Result<u64, String> {
    let invalid = || format!("\"{text}\" is not a time like 00:01:02,345");
    let number = |digits: &str| -> Result<u64, String> {
        if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(invalid());
        }
        digits.parse().map_err(|_| invalid())
    };
    let (clock, fraction) = text.split_once([',', '.']).unwrap_or((text, "0"));
    let fields: Vec<&str> = clock.split(':').collect();
    let (hours, minutes, seconds) = match fields[..] {
        [hours, minutes, seconds] => (number(hours)?, number(minutes)?, number(seconds)?),
        [minutes, seconds] => (0, number(minutes)?, number(seconds)?),
        _ => return Err(invalid()),
    };
    if minutes >= 60 || seconds >= 60 || fraction.len() > 3 {
        return Err(invalid());
    }
    let milliseconds = number(&format!("{fraction:0<3}"))?;
    Ok(((hours * 60 + minutes) * 60 + seconds) * WHOLE_MILLISECONDS_PER_SECOND + milliseconds)
}

const WHOLE_MILLISECONDS_PER_SECOND: u64 = 1000;
const MILLISECONDS_PER_MINUTE: u64 = 60 * WHOLE_MILLISECONDS_PER_SECOND;
const MILLISECONDS_PER_HOUR: u64 = 60 * MILLISECONDS_PER_MINUTE;

fn srt_timestamp(milliseconds: u64) -> String {
    format!(
        "{:02}:{:02}:{:02},{:03}",
        milliseconds / MILLISECONDS_PER_HOUR,
        milliseconds % MILLISECONDS_PER_HOUR / MILLISECONDS_PER_MINUTE,
        milliseconds % MILLISECONDS_PER_MINUTE / WHOLE_MILLISECONDS_PER_SECOND,
        milliseconds % WHOLE_MILLISECONDS_PER_SECOND
    )
}

pub fn format_srt(cues: &[SrtCue]) -> String {
    let mut text = String::new();
    for cue in cues {
        let _ = write!(
            text,
            "{}\n{} --> {}\n{}\n\n",
            cue.index,
            srt_timestamp(cue.start_ms),
            srt_timestamp(cue.end_ms),
            cue.text
        );
    }
    text
}

/// Re-time a subtitle file from one framerate to another.
pub fn retime_subtitles(opts: &RetimeOptions) -> Result<RetimeResult, RetimeError> {
    if !opts.input_file.exists() {
        return Err(RetimeError::NotFound(opts.input_file.clone()));
    }

    let src_fps = f64::from(opts.source_fps_num) / f64::from(opts.source_fps_den);
    let tgt_fps = f64::from(opts.target_fps_num) / f64::from(opts.target_fps_den);

    if src_fps <= 0.0 || tgt_fps <= 0.0 {
        return Err(RetimeError::InvalidFramerate);
    }

    let ratio = tgt_fps / src_fps;

    let content = decode_subtitle_text(&fs::read(&opts.input_file)?)?;
    let is_ttml = content.contains("<tt");

    let (output, entries) = if is_ttml {
        retime_ttml(&content, src_fps, tgt_fps, ratio, opts.stretch)
    } else {
        retime_srt(&content, ratio, opts.stretch)?
    };

    fs::write(&opts.output_file, &output)?;

    Ok(RetimeResult {
        output_file: opts.output_file.clone(),
        entries_processed: entries / 2,
        time_shift_ms: 0.0,
    })
}

fn retime_ttml(
    content: &str,
    src_fps: f64,
    tgt_fps: f64,
    ratio: f64,
    stretch: bool,
) -> (String, u32) {
    let mut output = String::with_capacity(content.len());
    let mut entries = 0u32;
    let mut remaining = content;

    while let Some(attr_pos) = find_time_attr(remaining) {
        let (prefix, attr_name, time_val, rest) = attr_pos;
        output.push_str(prefix);

        let t = timecode_to_seconds(time_val, src_fps);
        let new_t = if stretch { t / ratio } else { t };
        let new_time = seconds_to_timecode(new_t, tgt_fps);

        let _ = write!(output, "{}=\"{}\"", attr_name, new_time);
        remaining = rest;
        entries += 1;
    }
    output.push_str(remaining);

    (output, entries)
}

fn find_time_attr(s: &str) -> Option<(&str, &str, &str, &str)> {
    let patterns = ["begin=\"", "end=\""];

    let mut best: Option<(usize, &str)> = None;
    for pat in &patterns {
        if let Some(pos) = s.find(pat) {
            match best {
                None => best = Some((pos, pat)),
                Some((best_pos, _)) if pos < best_pos => best = Some((pos, pat)),
                _ => {}
            }
        }
    }

    let (pos, pat) = best?;
    let attr_name = &pat[..pat.len() - 2];
    let val_start = pos + pat.len();
    let val_end = s[val_start..].find('"')? + val_start;
    let time_val = &s[val_start..val_end];

    if time_val.len() >= 8 && time_val.as_bytes()[2] == b':' {
        let prefix = &s[..pos];
        let rest = &s[val_end + 1..];
        Some((prefix, attr_name, time_val, rest))
    } else {
        let skip_to = val_end + 1;
        let after = &s[skip_to..];
        let (sub_prefix, sub_attr, sub_val, sub_rest) = find_time_attr(after)?;
        let full_prefix_end = skip_to + sub_prefix.len();
        Some((&s[..full_prefix_end], sub_attr, sub_val, sub_rest))
    }
}

fn retime_srt(content: &str, ratio: f64, stretch: bool) -> Result<(String, u32), SubtitleError> {
    let mut cues = parse_srt(content)?;
    let scaled = |milliseconds: u64| (milliseconds as f64 / ratio).round() as u64;
    for (number, cue) in cues.iter_mut().enumerate() {
        cue.index = number as u32 + 1;
        if stretch {
            cue.start_ms = scaled(cue.start_ms);
            cue.end_ms = scaled(cue.end_ms);
        }
    }
    Ok((format_srt(&cues), cues.len() as u32 * 2))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_retime_srt_stretch() {
        let tmp = TempDir::new().unwrap();
        let input = tmp.path().join("test.srt");
        let output = tmp.path().join("out.srt");

        let srt_content =
            "1\n00:00:01,000 --> 00:00:02,000\nHello\n\n2\n00:00:03,000 --> 00:00:04,000\nWorld\n";
        fs::write(&input, srt_content).unwrap();

        let opts = RetimeOptions {
            input_file: input,
            output_file: output.clone(),
            source_fps_num: 24000,
            source_fps_den: 1001,
            target_fps_num: 24,
            target_fps_den: 1,
            stretch: true,
        };

        let result = retime_subtitles(&opts).unwrap();
        assert_eq!(result.entries_processed, 2);

        let out_content = fs::read_to_string(&output).unwrap();
        assert!(out_content.contains("-->"));
        assert!(out_content.contains("00:00:00,"));
    }

    #[test]
    fn test_retime_ttml() {
        let tmp = TempDir::new().unwrap();
        let input = tmp.path().join("test.ttml");
        let output = tmp.path().join("out.ttml");

        let ttml_content = r#"<?xml version="1.0"?>
<tt xmlns="http://www.w3.org/ns/ttml">
  <body>
    <div>
      <p begin="00:00:01:00" end="00:00:02:00">Hello</p>
      <p begin="00:00:03:00" end="00:00:04:00">World</p>
    </div>
  </body>
</tt>"#;
        fs::write(&input, ttml_content).unwrap();

        let opts = RetimeOptions {
            input_file: input,
            output_file: output.clone(),
            source_fps_num: 24,
            source_fps_den: 1,
            target_fps_num: 25,
            target_fps_den: 1,
            stretch: true,
        };

        let result = retime_subtitles(&opts).unwrap();
        assert_eq!(result.entries_processed, 2);

        let out_content = fs::read_to_string(&output).unwrap();
        assert!(out_content.contains("begin="));
        assert!(out_content.contains("end="));
    }

    #[test]
    fn test_missing_input() {
        let opts = RetimeOptions {
            input_file: PathBuf::from("/nonexistent/file.srt"),
            output_file: PathBuf::from("/tmp/out.srt"),
            source_fps_num: 24,
            source_fps_den: 1,
            target_fps_num: 25,
            target_fps_den: 1,
            stretch: false,
        };

        assert!(retime_subtitles(&opts).is_err());
    }

    #[test]
    fn test_invalid_framerate() {
        let tmp = TempDir::new().unwrap();
        let input = tmp.path().join("test.srt");
        fs::write(&input, "1\n00:00:01,000 --> 00:00:02,000\nHi\n").unwrap();

        let opts = RetimeOptions {
            input_file: input,
            output_file: tmp.path().join("out.srt"),
            source_fps_num: 0,
            source_fps_den: 1,
            target_fps_num: 24,
            target_fps_den: 1,
            stretch: false,
        };

        assert!(retime_subtitles(&opts).is_err());
    }

    #[test]
    fn test_no_stretch_passthrough() {
        let tmp = TempDir::new().unwrap();
        let input = tmp.path().join("test.srt");
        let output = tmp.path().join("out.srt");

        let srt_content = "1\n00:00:01,000 --> 00:00:02,000\nHello\n";
        fs::write(&input, srt_content).unwrap();

        let opts = RetimeOptions {
            input_file: input,
            output_file: output.clone(),
            source_fps_num: 24,
            source_fps_den: 1,
            target_fps_num: 25,
            target_fps_den: 1,
            stretch: false,
        };

        let result = retime_subtitles(&opts).unwrap();
        assert_eq!(result.entries_processed, 1);

        let out_content = fs::read_to_string(&output).unwrap();
        assert!(out_content.contains("00:00:01,000 --> 00:00:02,000"));
    }

    #[test]
    fn derives_end_time_from_ttml() {
        let xml = r#"<tt><body><div>
            <p begin="00:00:01:00" end="00:00:05:12">hello</p>
            <p begin="00:00:06:00" end="00:01:02:03">world</p>
        </div></body></tt>"#;
        let d = subtitle_end_time_seconds(xml, 24.0).unwrap();
        assert!((d - 62.125).abs() < 1e-6, "got {d}");
    }

    #[test]
    fn a_cue_ending_on_a_frame_ends_at_that_frame() {
        for rate in [24u32, 25, 30, 48, 50, 60, 96, 100, 120] {
            for frame in 1..rate * 3 {
                let xml = format!(
                    "<dcst:SubtitleReel xmlns:dcst=\"http://www.smpte-ra.org/schemas/428-7/2010/DCST\">\
                     <dcst:TimeCodeRate>{rate}</dcst:TimeCodeRate><dcst:SubtitleList><dcst:Font>\
                     <dcst:Subtitle TimeIn=\"00:00:00:00\" TimeOut=\"00:00:{:02}:{:02}\">\
                     <dcst:Text>Line</dcst:Text></dcst:Subtitle></dcst:Font>\
                     </dcst:SubtitleList></dcst:SubtitleReel>",
                    frame / rate,
                    frame % rate
                );
                assert_eq!(
                    subtitle_end_frame(&xml, f64::from(rate)),
                    Some(frame),
                    "frame {frame} at {rate} fps"
                );
            }
        }
    }

    #[test]
    fn derives_end_time_from_interop_timeout() {
        let xml = r#"<DCSubtitle><Subtitle TimeIn="00:00:01:00" TimeOut="00:00:10:12"><Text>x</Text></Subtitle></DCSubtitle>"#;
        let d = subtitle_end_time_seconds(xml, 24.0).unwrap();
        assert!((d - 10.048).abs() < 1e-6, "got {d}");
    }

    #[test]
    fn derives_end_time_from_smpte_time_code_rate_and_start_time() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<SubtitleReel xmlns="http://www.smpte-ra.org/schemas/428-7/2010/DCST">
  <EditRate>25 1</EditRate>
  <TimeCodeRate>25</TimeCodeRate>
  <StartTime>00:00:02:00</StartTime>
  <SubtitleList>
    <Font ID="theFont" Size="42">
      <Subtitle SpotNumber="1" TimeIn="00:00:03:00" TimeOut="00:00:12:05">
        <Text Valign="bottom" Vposition="8" Halign="center">hello</Text>
      </Subtitle>
    </Font>
  </SubtitleList>
</SubtitleReel>"#;
        let d = subtitle_end_time_seconds(xml, 24.0).unwrap();
        assert!((d - 10.2).abs() < 1e-6, "got {d}");
    }

    #[test]
    fn end_time_is_none_without_timing() {
        assert!(subtitle_end_time_seconds("<tt><body><p>no times</p></body></tt>", 24.0).is_none());
    }

    #[test]
    fn parse_srt_reads_indexed_cues() {
        let srt = "1\n00:00:01,000 --> 00:00:04,000\nHello world\n\n2\n00:00:05,000 --> 00:00:08,500\nSecond\nline\n";
        let cues = parse_srt(srt).unwrap();
        assert_eq!(cues.len(), 2);
        assert_eq!(cues[0].index, 1);
        assert_eq!(cues[0].start_ms, 1000);
        assert_eq!(cues[0].end_ms, 4000);
        assert_eq!(cues[0].text, "Hello world");
        assert_eq!(cues[1].start_ms, 5000);
        assert_eq!(cues[1].end_ms, 8500);
        assert_eq!(cues[1].text, "Second\nline");
    }

    #[test]
    fn format_srt_writes_what_parse_srt_reads_back() {
        let cues = vec![
            SrtCue {
                index: 1,
                start_ms: 1_000,
                end_ms: 4_250,
                text: "Hello world".to_string(),
            },
            SrtCue {
                index: 2,
                start_ms: 3_725_042,
                end_ms: 3_726_000,
                text: "Second\nline".to_string(),
            },
        ];
        let text = format_srt(&cues);
        assert!(
            text.contains("2\n01:02:05,042 --> 01:02:06,000\nSecond\nline\n"),
            "{text}"
        );
        assert_eq!(parse_srt(&text).unwrap(), cues);
    }

    #[test]
    fn a_counter_line_that_is_no_number_is_skipped_before_a_timing_line() {
        let cues = parse_srt("1\n00:00:01,000 --> 00:00:02,000\none\n\n21 lol jk\n00:00:03,000 --> 00:00:04,000\ntwo\n").unwrap();
        let texts: Vec<&str> = cues.iter().map(|cue| cue.text.as_str()).collect();
        assert_eq!(texts, vec!["one", "two"]);
        let error = parse_srt("21 lol jk\nno timing here\n")
            .unwrap_err()
            .to_string();
        assert!(error.contains("line 1"), "{error}");
    }

    #[test]
    fn parse_srt_tolerates_missing_index_line() {
        let srt = "00:00:01,000 --> 00:00:02,000\nNo index\n";
        let cues = parse_srt(srt).unwrap();
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].text, "No index");
    }

    #[test]
    fn end_time_ignores_attributes_merely_ending_in_end() {
        let xml =
            r#"<tt backend="00:99:99:99"><p begin="00:00:00:00" end="00:00:02:00">x</p></tt>"#;
        let d = subtitle_end_time_seconds(xml, 24.0).unwrap();
        assert!((d - 2.0).abs() < 1e-6, "got {d}");
    }
}
