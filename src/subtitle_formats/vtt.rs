use super::{HAlign, Rgba, StyledCue, StyledRun, SubtitleError, VAlign};

pub fn parse_vtt(content: &str) -> Result<Vec<StyledCue>, SubtitleError> {
    let mut lines = content.lines().enumerate().peekable();
    let header = lines.next().map(|(_, line)| line).unwrap_or_default();
    if !(header == "WEBVTT" || header.starts_with("WEBVTT ") || header.starts_with("WEBVTT\t")) {
        return Err(SubtitleError::Parse(
            "not a WebVTT file: the first line is not WEBVTT".into(),
        ));
    }
    // webvtt header lines such as X-TIMESTAMP-MAP run up to the first blank line
    while lines.next_if(|(_, line)| !line.trim().is_empty()).is_some() {}
    let mut cues = Vec::new();
    while lines.peek().is_some() {
        let block: Vec<(usize, &str)> = lines
            .by_ref()
            .skip_while(|(_, line)| line.trim().is_empty())
            .take_while(|(_, line)| !line.trim().is_empty())
            .collect();
        let Some(&(_, first)) = block.first() else {
            break;
        };
        if ["NOTE", "STYLE", "REGION"]
            .iter()
            .any(|keyword| first == *keyword || first.starts_with(&format!("{keyword} ")))
        {
            continue;
        }
        // a cue may start with an identifier line before its timing line
        let timing_at = usize::from(!first.contains("-->"));
        // the webvtt parsing rules drop a block with no timing line
        let Some(&(line_index, timing)) = block
            .get(timing_at)
            .filter(|(_, line)| line.contains("-->"))
        else {
            continue;
        };
        let invalid = |reason: String| {
            SubtitleError::Parse(format!("WebVTT line {}: {reason}", line_index + 1))
        };
        let (start, rest) = timing
            .split_once("-->")
            .ok_or_else(|| invalid(format!("\"{timing}\" has no -->")))?;
        let mut rest = rest.split_whitespace();
        let end = rest
            .next()
            .ok_or_else(|| invalid(format!("\"{timing}\" has no end time")))?;
        let start_ms = vtt_timestamp_ms(start.trim()).map_err(invalid)?;
        let end_ms = vtt_timestamp_ms(end).map_err(invalid)?;
        let payload: Vec<&str> = block[timing_at + 1..]
            .iter()
            .map(|(_, line)| *line)
            .collect();
        let runs = payload_runs(&payload.join("\n"));
        if runs.iter().all(|run| run.text.trim().is_empty()) {
            continue;
        }
        let mut cue = StyledCue::text(start_ms, end_ms, runs);
        for setting in rest {
            apply_setting(&mut cue, setting).map_err(invalid)?;
        }
        cues.push(cue);
    }
    Ok(cues)
}

fn vtt_timestamp_ms(text: &str) -> Result<u64, String> {
    let invalid = || format!("\"{text}\" is not a time like 00:01:02.345");
    let number = |digits: &str| -> Result<u64, String> {
        if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(invalid());
        }
        digits.parse().map_err(|_| invalid())
    };
    let (clock, fraction) = text.split_once('.').ok_or_else(invalid)?;
    let fields: Vec<&str> = clock.split(':').collect();
    let (hours, minutes, seconds) = match fields[..] {
        [hours, minutes, seconds] => (number(hours)?, number(minutes)?, number(seconds)?),
        [minutes, seconds] => (0, number(minutes)?, number(seconds)?),
        _ => return Err(invalid()),
    };
    if minutes >= 60 || seconds >= 60 || fraction.len() != 3 {
        return Err(invalid());
    }
    Ok(((hours * 60 + minutes) * 60 + seconds) * 1000 + number(fraction)?)
}

fn apply_setting(cue: &mut StyledCue, setting: &str) -> Result<(), String> {
    let (name, value) = setting
        .split_once(':')
        .ok_or_else(|| format!("cue setting \"{setting}\" has no value"))?;
    let value = value.split(',').next().unwrap_or_default();
    match name {
        "align" => {
            cue.align = match value {
                "start" | "left" => Some(HAlign::Left),
                "center" | "middle" => Some(HAlign::Center),
                "end" | "right" => Some(HAlign::Right),
                _ => {
                    return Err(format!(
                        "align:{value} is not start, center, end, left or right"
                    ));
                }
            }
        }
        "line" => {
            if let Some(percent) = value.strip_suffix('%') {
                let percent: f32 = percent
                    .parse()
                    .map_err(|_| format!("line:{value} is not a percentage"))?;
                if percent < 50.0 {
                    cue.valign = Some(VAlign::Top);
                    cue.vposition = Some(percent);
                } else {
                    cue.valign = Some(VAlign::Bottom);
                    cue.vposition = Some(100.0 - percent);
                }
            } else {
                // WebVTT counts line numbers from the top, and negative ones from the bottom
                let line: i32 = value
                    .parse()
                    .map_err(|_| format!("line:{value} is not a line number"))?;
                cue.valign = Some(if line < 0 {
                    VAlign::Bottom
                } else {
                    VAlign::Top
                });
            }
        }
        "position" | "size" | "vertical" | "region" => {}
        _ => return Err(format!("\"{name}\" is not a WebVTT cue setting")),
    }
    Ok(())
}

// the WebVTT default colour classes
const COLOUR_CLASSES: [(&str, [u8; 3]); 8] = [
    ("white", [255, 255, 255]),
    ("lime", [0, 255, 0]),
    ("cyan", [0, 255, 255]),
    ("red", [255, 0, 0]),
    ("yellow", [255, 255, 0]),
    ("magenta", [255, 0, 255]),
    ("blue", [0, 0, 255]),
    ("black", [0, 0, 0]),
];

fn payload_runs(payload: &str) -> Vec<StyledRun> {
    let plain = StyledRun::plain("");
    let mut open_tags: Vec<StyledRun> = Vec::new();
    let mut runs: Vec<StyledRun> = Vec::new();
    let mut rest = payload;
    let push = |runs: &mut Vec<StyledRun>, style: &StyledRun, text: &str| {
        if let Some(last) = runs.last_mut()
            && last.italic == style.italic
            && last.bold == style.bold
            && last.underline == style.underline
            && last.color == style.color
        {
            last.text.push_str(text);
            return;
        }
        runs.push(StyledRun {
            text: text.to_string(),
            ..style.clone()
        });
    };
    while let Some(character) = rest.chars().next() {
        let style = open_tags.last().unwrap_or(&plain).clone();
        if character == '<'
            && let Some(end) = rest.find('>')
        {
            let tag = &rest[1..end];
            rest = &rest[end + 1..];
            if tag.starts_with('/') {
                open_tags.pop();
                continue;
            }
            // karaoke timestamps like <00:00:01.000> are not spans
            if tag.starts_with(|c: char| c.is_ascii_digit()) {
                continue;
            }
            let name = tag.split(['.', ' ']).next().unwrap_or_default();
            let mut next = style;
            match name {
                "i" => next.italic = true,
                "b" => next.bold = true,
                "u" => next.underline = true,
                _ => {}
            }
            for class in tag.split(' ').next().unwrap_or_default().split('.').skip(1) {
                if let Some((_, [r, g, b])) = COLOUR_CLASSES.iter().find(|(name, _)| *name == class)
                {
                    next.color = Some(Rgba {
                        r: *r,
                        g: *g,
                        b: *b,
                        a: u8::MAX,
                    });
                }
            }
            open_tags.push(next);
            continue;
        }
        if character == '&'
            && let Some(end) = rest.find(';')
            && let Some(decoded) = entity(&rest[1..end])
        {
            push(&mut runs, &style, &decoded.to_string());
            rest = &rest[end + 1..];
            continue;
        }
        push(&mut runs, &style, &character.to_string());
        rest = &rest[character.len_utf8()..];
    }
    runs
}

fn entity(name: &str) -> Option<char> {
    match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "nbsp" => Some('\u{a0}'),
        "lrm" => Some('\u{200e}'),
        "rlm" => Some('\u{200f}'),
        _ => {
            let number = name.strip_prefix('#')?;
            let code = match number.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => number.parse().ok()?,
            };
            char::from_u32(code)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_lines_and_blocks_with_no_timing_are_skipped() {
        let cues = parse_vtt(
            "WEBVTT\nX-TIMESTAMP-MAP=MPEGTS:900000,LOCAL:00:00:00.000\nKind: captions\n\n\
             X-TIMESTAMP-MAP=LOCAL:00:00:02.000,MPEGTS:1080000\n\n\
             00:01.000 --> 00:02.000\nhello\n",
        )
        .unwrap();
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].plain_text(), "hello");
    }

    const SAMPLE: &str = "WEBVTT - a sample\n\n\
        NOTE this block is a comment\n\n\
        STYLE\n::cue { color: red }\n\n\
        intro\n00:01.000 --> 00:02.500 align:start line:10%\n<v Narrator><i>Hello</i> &amp; <c.yellow>welcome</c></v>\n\n\
        01:00:00.000 --> 01:00:01.000 line:-1\nsecond <00:00:00.500>line\nnext row\n";

    #[test]
    fn webvtt_cues_keep_their_styles_entities_and_settings() {
        let cues = parse_vtt(SAMPLE).unwrap();
        assert_eq!(cues.len(), 2);
        let first = &cues[0];
        assert_eq!((first.start_ms, first.end_ms), (1000, 2500));
        assert_eq!(first.plain_text(), "Hello & welcome");
        assert!(first.runs[0].italic);
        assert_eq!(first.runs[0].text, "Hello");
        assert_eq!(
            first.runs.last().unwrap().color,
            Some(Rgba {
                r: 255,
                g: 255,
                b: 0,
                a: 255
            })
        );
        assert_eq!(first.align, Some(HAlign::Left));
        assert_eq!(first.valign, Some(VAlign::Top));
        assert_eq!(first.vposition, Some(10.0));

        let second = &cues[1];
        assert_eq!(second.start_ms, 3_600_000);
        assert_eq!(second.plain_text(), "second line\nnext row");
        assert_eq!(second.valign, Some(VAlign::Bottom));
    }

    #[test]
    fn a_bad_timestamp_is_refused_with_its_line() {
        let error = parse_vtt("WEBVTT\n\n00:01,000 --> 00:02.000\nx\n")
            .unwrap_err()
            .to_string();
        assert!(error.contains("line 3"), "{error}");
    }
}
