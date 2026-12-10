use super::{ParsedCues, StyledCue, StyledRun, SubtitleError};

// Spruce STL time codes count frames at the rate of the video the file was made for
pub fn parse_spruce_stl(content: &str, frame_rate: f64) -> Result<ParsedCues, SubtitleError> {
    let mut style = StyledRun::plain("");
    let mut warnings = Vec::new();
    let mut cues = Vec::new();
    for (index, raw) in content.lines().enumerate() {
        let line = raw.trim();
        let invalid = |reason: String| {
            SubtitleError::Parse(format!("Spruce STL line {}: {reason}", index + 1))
        };
        if line.is_empty() || line.starts_with("//") {
            continue;
        }
        if let Some(directive) = line.strip_prefix('$') {
            let (name, value) = directive
                .split_once('=')
                .ok_or_else(|| invalid(format!("\"{line}\" has no =")))?;
            let on = value.trim().eq_ignore_ascii_case("true");
            match name.trim() {
                "Bold" => style.bold = on,
                "Italic" => style.italic = on,
                "Underlined" => style.underline = on,
                other => {
                    let warning = format!("${other}");
                    if !warnings.contains(&warning) {
                        warnings.push(warning);
                    }
                }
            }
            continue;
        }
        let mut fields = line.splitn(3, ',');
        let (Some(start), Some(end), Some(text)) = (fields.next(), fields.next(), fields.next())
        else {
            return Err(invalid(format!(
                "\"{line}\" is not a start , end , text line"
            )));
        };
        let start_ms = spruce_time_ms(start.trim(), frame_rate).map_err(invalid)?;
        let end_ms = spruce_time_ms(end.trim(), frame_rate).map_err(invalid)?;
        let runs = text_runs(text.trim(), &style);
        if runs.iter().any(|run| !run.text.trim().is_empty()) {
            cues.push(StyledCue::text(start_ms, end_ms, runs));
        }
    }
    if cues.is_empty() {
        return Err(SubtitleError::Parse("no Spruce STL subtitles found".into()));
    }
    Ok(ParsedCues { cues, warnings })
}

fn spruce_time_ms(text: &str, frame_rate: f64) -> Result<u64, String> {
    let fields: Vec<u64> = text
        .split(':')
        .map(|field| field.trim().parse::<u64>())
        .collect::<Result<_, _>>()
        .map_err(|_| format!("\"{text}\" is not a time like 00:01:02:12"))?;
    let [hours, minutes, seconds, frames] = fields[..] else {
        return Err(format!("\"{text}\" is not a time like 00:01:02:12"));
    };
    let whole_seconds = (hours * 60 + minutes) * 60 + seconds;
    Ok(whole_seconds * 1000 + (frames as f64 * 1000.0 / frame_rate).round() as u64)
}

fn text_runs(text: &str, initial: &StyledRun) -> Vec<StyledRun> {
    let mut style = initial.clone();
    let mut runs: Vec<StyledRun> = Vec::new();
    let mut current = String::new();
    let mut characters = text.chars();
    while let Some(character) = characters.next() {
        let toggle: Option<fn(&mut StyledRun)> = match character {
            '|' => {
                current = current.trim_end().to_string();
                current.push('\n');
                continue;
            }
            '^' => match characters.next() {
                Some('B') => Some(|style| style.bold = !style.bold),
                Some('I') => Some(|style| style.italic = !style.italic),
                Some('U') => Some(|style| style.underline = !style.underline),
                _ => None,
            },
            _ => {
                if !(current.ends_with('\n') && character == ' ') {
                    current.push(character);
                }
                continue;
            }
        };
        if !current.is_empty() {
            runs.push(StyledRun {
                text: std::mem::take(&mut current),
                ..style.clone()
            });
        }
        if let Some(toggle) = toggle {
            toggle(&mut style);
        }
    }
    if !current.is_empty() {
        runs.push(StyledRun {
            text: current,
            ..style
        });
    }
    runs
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "$FontName = Arial\n$Italic = False\n// a comment\n\
        00:00:41:09 , 00:00:42:21 , This is a subtitle | and that's a line break\n\
        00:01:01:01 , 00:01:02:10 , Some ^Bbold^B and ^Iitalic^I.\n";

    #[test]
    fn spruce_lines_read_with_breaks_toggles_and_frame_times() {
        let parsed = parse_spruce_stl(SAMPLE, 25.0).unwrap();
        assert_eq!(parsed.warnings, vec!["$FontName".to_string()]);
        let first = &parsed.cues[0];
        assert_eq!((first.start_ms, first.end_ms), (41_360, 42_840));
        assert_eq!(
            first.plain_text(),
            "This is a subtitle\nand that's a line break"
        );
        let styles: Vec<(&str, bool, bool)> = parsed.cues[1]
            .runs
            .iter()
            .map(|run| (run.text.as_str(), run.bold, run.italic))
            .collect();
        assert_eq!(
            styles,
            vec![
                ("Some ", false, false),
                ("bold", true, false),
                (" and ", false, false),
                ("italic", false, true),
                (".", false, false)
            ]
        );
    }

    #[test]
    fn a_line_with_no_text_field_is_refused() {
        let error = parse_spruce_stl("00:00:01:00 , 00:00:02:00\n", 25.0)
            .unwrap_err()
            .to_string();
        assert!(error.contains("line 1"), "{error}");
    }
}
