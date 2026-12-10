use std::io::Read as _;
use std::path::Path;

use super::text::decode_subtitle_text;
use super::{
    ParsedCues, StyledCue, StyledRun, SubtitleError, ass, fcpxml, interop, mks, pac, scc, spruce,
    srt, stl, vtt,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubtitleInputKind {
    Srt,
    Ass,
    Vtt,
    Pac,
    EbuStl,
    SpruceStl,
    Scc,
    Mks,
    Fcpxml,
    InteropPng,
    // SMPTE ST 428-7 or Interop text subtitles, which the wizards package as they are
    DcpXml,
}

const DETECTION_BYTES: u64 = 4096;

pub fn detect_subtitle_kind(path: &Path) -> Result<SubtitleInputKind, SubtitleError> {
    let mut head = Vec::new();
    std::fs::File::open(path)?
        .take(DETECTION_BYTES)
        .read_to_end(&mut head)?;
    let text = String::from_utf8_lossy(&head);
    let text = text.trim_start_matches('\u{feff}');
    // DCP-o-matic reads a WebVTT file whatever its extension, since some are named .srt
    if text.starts_with("WEBVTT") {
        return Ok(SubtitleInputKind::Vtt);
    }
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or("")
        .to_lowercase();
    match extension.as_str() {
        "srt" => Ok(SubtitleInputKind::Srt),
        "ass" | "ssa" => Ok(SubtitleInputKind::Ass),
        "vtt" | "webvtt" => Ok(SubtitleInputKind::Vtt),
        "pac" => Ok(SubtitleInputKind::Pac),
        // EBU STL headers carry STL25.01 or a similar disk format code at bytes 3 to 10
        "stl" if head.get(3..6) == Some(b"STL".as_slice()) => Ok(SubtitleInputKind::EbuStl),
        "stl" => Ok(SubtitleInputKind::SpruceStl),
        "scc" => Ok(SubtitleInputKind::Scc),
        "mks" | "mkv" => Ok(SubtitleInputKind::Mks),
        "fcpxml" => Ok(SubtitleInputKind::Fcpxml),
        "xml" if text.contains("DCSubtitle") && text.to_lowercase().contains("<image") => {
            Ok(SubtitleInputKind::InteropPng)
        }
        "xml" => Ok(SubtitleInputKind::DcpXml),
        other => Err(SubtitleError::Parse(format!(
            "unsupported subtitle format '.{other}'"
        ))),
    }
}

// frame_rate is the rate Spruce STL frame counts are read at
pub fn load_styled_cues(path: &Path, frame_rate: f64) -> Result<ParsedCues, SubtitleError> {
    let bytes = || std::fs::read(path).map_err(SubtitleError::from);
    let text = || decode_subtitle_text(&bytes()?);
    let without_warnings = |cues: Vec<StyledCue>| ParsedCues {
        cues,
        warnings: Vec::new(),
    };
    let parsed = match detect_subtitle_kind(path)? {
        SubtitleInputKind::Srt => srt::parse_srt_styled(&text()?)?,
        SubtitleInputKind::Ass => ass::parse_ass(&text()?)?,
        SubtitleInputKind::Vtt => without_warnings(vtt::parse_vtt(&text()?)?),
        SubtitleInputKind::Pac => without_warnings(pac::parse_pac(&bytes()?, pac::CODEPAGE_LATIN)?),
        SubtitleInputKind::EbuStl => without_warnings(stl::parse_stl(&bytes()?)?),
        SubtitleInputKind::SpruceStl => spruce::parse_spruce_stl(&text()?, frame_rate)?,
        SubtitleInputKind::Scc => without_warnings(
            scc::parse_scc(&text()?)
                .map_err(SubtitleError::Parse)?
                .into_iter()
                .map(|cue| {
                    StyledCue::text(cue.start_ms, cue.end_ms, vec![StyledRun::plain(cue.text)])
                })
                .collect(),
        ),
        SubtitleInputKind::Mks => mks::parse_mks(path, None)?,
        SubtitleInputKind::Fcpxml => without_warnings(fcpxml::parse_fcpxml(&text()?)?),
        SubtitleInputKind::InteropPng => without_warnings(interop::parse_interop_png(path)?),
        SubtitleInputKind::DcpXml => {
            return Err(SubtitleError::Parse(format!(
                "{} is DCP subtitle XML, which is packaged as it is rather than read as cues",
                path.display()
            )));
        }
    };
    let cues: Vec<StyledCue> = parsed
        .cues
        .into_iter()
        .filter(|cue| cue.image.is_some() || cue.runs.iter().any(|run| !run.text.trim().is_empty()))
        .collect();
    if cues.is_empty() {
        return Err(SubtitleError::Parse(format!(
            "no subtitle cues in {}",
            path.display()
        )));
    }
    Ok(ParsedCues {
        cues,
        warnings: parsed.warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_webvtt_file_named_srt_and_a_latin_1_srt_both_load() {
        let directory = tempfile::tempdir().unwrap();
        let named_srt = directory.path().join("cues.srt");
        std::fs::write(
            &named_srt,
            "WEBVTT\n\n00:01.000 --> 00:02.000\n<i>vtt</i>\n",
        )
        .unwrap();
        let loaded = load_styled_cues(&named_srt, 24.0).unwrap();
        assert!(loaded.cues[0].runs[0].italic);

        let latin_1 = directory.path().join("latin.srt");
        std::fs::write(
            &latin_1,
            b"1\r\n00:00:01,000 --> 00:00:02,000\r\nGar\xE7on, un caf\xE9 cr\xE8me tr\xE8s chaud\r\n",
        )
        .unwrap();
        let loaded = load_styled_cues(&latin_1, 24.0).unwrap();
        assert_eq!(
            loaded.cues[0].plain_text(),
            "Garçon, un café crème très chaud"
        );
    }

    #[test]
    fn stl_files_are_told_apart_by_their_header() {
        let directory = tempfile::tempdir().unwrap();
        let spruce = directory.path().join("spruce.stl");
        std::fs::write(&spruce, "00:00:01:00 , 00:00:02:00 , Hello\n").unwrap();
        assert_eq!(
            detect_subtitle_kind(&spruce).unwrap(),
            SubtitleInputKind::SpruceStl
        );
        let ebu = directory.path().join("ebu.stl");
        std::fs::write(&ebu, b"850STL25.01100").unwrap();
        assert_eq!(
            detect_subtitle_kind(&ebu).unwrap(),
            SubtitleInputKind::EbuStl
        );
    }
}
