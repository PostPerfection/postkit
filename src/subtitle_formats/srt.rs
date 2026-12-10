use std::fmt::Write as _;

use super::ass::{
    DEFAULT_PLAY_RES_Y, OverrideContext, OverrideState, apply_overrides, cue_vposition,
};
use super::{HAlign, ParsedCues, Rgba, StyledCue, SubtitleError, VAlign};
use crate::subtitle_retime::{SrtCue, parse_srt};

pub fn parse_srt_styled(content: &str) -> Result<ParsedCues, SubtitleError> {
    let mut warnings = Vec::new();
    let mut cues = Vec::new();
    for cue in parse_srt(content)? {
        let styled = styled_srt_cue(&cue, &mut warnings).map_err(|reason| {
            SubtitleError::Parse(format!("SRT cue \"{}\": {reason}", cue.text))
        })?;
        if styled.runs.iter().any(|run| !run.text.trim().is_empty()) {
            cues.push(styled);
        }
    }
    Ok(ParsedCues { cues, warnings })
}

fn starts_with_ignoring_case(text: &str, prefix: &str) -> bool {
    text.is_char_boundary(prefix.len().min(text.len()))
        && text.len() >= prefix.len()
        && text[..prefix.len()].eq_ignore_ascii_case(prefix)
}

type StyleSetter = fn(&mut OverrideState, bool);

// libsub reads the brace forms too, which some subtitle editors write
const STYLE_TAGS: [(&str, &str, StyleSetter); 6] = [
    ("<i>", "</i>", |state, on| state.italic = on),
    ("<b>", "</b>", |state, on| state.bold = on),
    ("<u>", "</u>", |state, on| state.underline = on),
    ("{i}", "{/i}", |state, on| state.italic = on),
    ("{b}", "{/b}", |state, on| state.bold = on),
    ("{u}", "{/u}", |state, on| state.underline = on),
];

fn styled_srt_cue(cue: &SrtCue, warnings: &mut Vec<String>) -> Result<StyledCue, String> {
    let context = OverrideContext::without_script();
    let mut state = OverrideState::new(&context);
    let mut colours_before_font_tags: Vec<Option<Rgba>> = Vec::new();
    let mut runs = Vec::new();
    let mut current = String::new();
    let mut rest = cue.text.as_str();

    'characters: while let Some(character) = rest.chars().next() {
        for (open, close, set) in STYLE_TAGS {
            for (tag, on) in [(open, true), (close, false)] {
                if starts_with_ignoring_case(rest, tag) {
                    if !current.is_empty() {
                        runs.push(state.run(std::mem::take(&mut current)));
                    }
                    set(&mut state, on);
                    rest = &rest[tag.len()..];
                    continue 'characters;
                }
            }
        }
        if starts_with_ignoring_case(rest, "<font") || starts_with_ignoring_case(rest, "</font>") {
            let end = rest.find('>').ok_or("a <font> tag has no closing >")?;
            if !current.is_empty() {
                runs.push(state.run(std::mem::take(&mut current)));
            }
            let tag = &rest[..end];
            if tag.starts_with("</") {
                if let Some(colour) = colours_before_font_tags.pop() {
                    state.color = colour;
                }
            } else {
                colours_before_font_tags.push(state.color);
                if let Some(colour) = font_tag_colour(tag)? {
                    state.color = Some(colour);
                }
            }
            rest = &rest[end + 1..];
            continue;
        }
        if rest.starts_with("{\\") {
            let end = rest.find('}').ok_or("an override block has no closing }")?;
            if !current.is_empty() {
                runs.push(state.run(std::mem::take(&mut current)));
            }
            apply_overrides(&rest[1..end], &mut state, &context, warnings);
            rest = &rest[end + 1..];
            continue;
        }
        current.push(character);
        rest = &rest[character.len_utf8()..];
    }
    if !current.is_empty() {
        runs.push(state.run(current));
    }
    let vposition = cue_vposition(state.valign, state.position_y, None, DEFAULT_PLAY_RES_Y);
    Ok(StyledCue {
        align: state.align,
        valign: state.valign,
        vposition,
        ..StyledCue::text(cue.start_ms, cue.end_ms, runs)
    })
}

// the CSS colour names ffmpeg reads, which some SRT tools write in place of a hex value
const NAMED_COLOURS: [(&str, [u8; 3]); 140] = [
    ("aliceblue", [240, 248, 255]),
    ("antiquewhite", [250, 235, 215]),
    ("aqua", [0, 255, 255]),
    ("aquamarine", [127, 255, 212]),
    ("azure", [240, 255, 255]),
    ("beige", [245, 245, 220]),
    ("bisque", [255, 228, 196]),
    ("black", [0, 0, 0]),
    ("blanchedalmond", [255, 235, 205]),
    ("blue", [0, 0, 255]),
    ("blueviolet", [138, 43, 226]),
    ("brown", [165, 42, 42]),
    ("burlywood", [222, 184, 135]),
    ("cadetblue", [95, 158, 160]),
    ("chartreuse", [127, 255, 0]),
    ("chocolate", [210, 105, 30]),
    ("coral", [255, 127, 80]),
    ("cornflowerblue", [100, 149, 237]),
    ("cornsilk", [255, 248, 220]),
    ("crimson", [220, 20, 60]),
    ("cyan", [0, 255, 255]),
    ("darkblue", [0, 0, 139]),
    ("darkcyan", [0, 139, 139]),
    ("darkgoldenrod", [184, 134, 11]),
    ("darkgray", [169, 169, 169]),
    ("darkgreen", [0, 100, 0]),
    ("darkkhaki", [189, 183, 107]),
    ("darkmagenta", [139, 0, 139]),
    ("darkolivegreen", [85, 107, 47]),
    ("darkorange", [255, 140, 0]),
    ("darkorchid", [153, 50, 204]),
    ("darkred", [139, 0, 0]),
    ("darksalmon", [233, 150, 122]),
    ("darkseagreen", [143, 188, 143]),
    ("darkslateblue", [72, 61, 139]),
    ("darkslategray", [47, 79, 79]),
    ("darkturquoise", [0, 206, 209]),
    ("darkviolet", [148, 0, 211]),
    ("deeppink", [255, 20, 147]),
    ("deepskyblue", [0, 191, 255]),
    ("dimgray", [105, 105, 105]),
    ("dodgerblue", [30, 144, 255]),
    ("firebrick", [178, 34, 34]),
    ("floralwhite", [255, 250, 240]),
    ("forestgreen", [34, 139, 34]),
    ("fuchsia", [255, 0, 255]),
    ("gainsboro", [220, 220, 220]),
    ("ghostwhite", [248, 248, 255]),
    ("gold", [255, 215, 0]),
    ("goldenrod", [218, 165, 32]),
    ("gray", [128, 128, 128]),
    ("green", [0, 128, 0]),
    ("greenyellow", [173, 255, 47]),
    ("honeydew", [240, 255, 240]),
    ("hotpink", [255, 105, 180]),
    ("indianred", [205, 92, 92]),
    ("indigo", [75, 0, 130]),
    ("ivory", [255, 255, 240]),
    ("khaki", [240, 230, 140]),
    ("lavender", [230, 230, 250]),
    ("lavenderblush", [255, 240, 245]),
    ("lawngreen", [124, 252, 0]),
    ("lemonchiffon", [255, 250, 205]),
    ("lightblue", [173, 216, 230]),
    ("lightcoral", [240, 128, 128]),
    ("lightcyan", [224, 255, 255]),
    ("lightgoldenrodyellow", [250, 250, 210]),
    ("lightgreen", [144, 238, 144]),
    ("lightgrey", [211, 211, 211]),
    ("lightpink", [255, 182, 193]),
    ("lightsalmon", [255, 160, 122]),
    ("lightseagreen", [32, 178, 170]),
    ("lightskyblue", [135, 206, 250]),
    ("lightslategray", [119, 136, 153]),
    ("lightsteelblue", [176, 196, 222]),
    ("lightyellow", [255, 255, 224]),
    ("lime", [0, 255, 0]),
    ("limegreen", [50, 205, 50]),
    ("linen", [250, 240, 230]),
    ("magenta", [255, 0, 255]),
    ("maroon", [128, 0, 0]),
    ("mediumaquamarine", [102, 205, 170]),
    ("mediumblue", [0, 0, 205]),
    ("mediumorchid", [186, 85, 211]),
    ("mediumpurple", [147, 112, 216]),
    ("mediumseagreen", [60, 179, 113]),
    ("mediumslateblue", [123, 104, 238]),
    ("mediumspringgreen", [0, 250, 154]),
    ("mediumturquoise", [72, 209, 204]),
    ("mediumvioletred", [199, 21, 133]),
    ("midnightblue", [25, 25, 112]),
    ("mintcream", [245, 255, 250]),
    ("mistyrose", [255, 228, 225]),
    ("moccasin", [255, 228, 181]),
    ("navajowhite", [255, 222, 173]),
    ("navy", [0, 0, 128]),
    ("oldlace", [253, 245, 230]),
    ("olive", [128, 128, 0]),
    ("olivedrab", [107, 142, 35]),
    ("orange", [255, 165, 0]),
    ("orangered", [255, 69, 0]),
    ("orchid", [218, 112, 214]),
    ("palegoldenrod", [238, 232, 170]),
    ("palegreen", [152, 251, 152]),
    ("paleturquoise", [175, 238, 238]),
    ("palevioletred", [216, 112, 147]),
    ("papayawhip", [255, 239, 213]),
    ("peachpuff", [255, 218, 185]),
    ("peru", [205, 133, 63]),
    ("pink", [255, 192, 203]),
    ("plum", [221, 160, 221]),
    ("powderblue", [176, 224, 230]),
    ("purple", [128, 0, 128]),
    ("red", [255, 0, 0]),
    ("rosybrown", [188, 143, 143]),
    ("royalblue", [65, 105, 225]),
    ("saddlebrown", [139, 69, 19]),
    ("salmon", [250, 128, 114]),
    ("sandybrown", [244, 164, 96]),
    ("seagreen", [46, 139, 87]),
    ("seashell", [255, 245, 238]),
    ("sienna", [160, 82, 45]),
    ("silver", [192, 192, 192]),
    ("skyblue", [135, 206, 235]),
    ("slateblue", [106, 90, 205]),
    ("slategray", [112, 128, 144]),
    ("snow", [255, 250, 250]),
    ("springgreen", [0, 255, 127]),
    ("steelblue", [70, 130, 180]),
    ("tan", [210, 180, 140]),
    ("teal", [0, 128, 128]),
    ("thistle", [216, 191, 216]),
    ("tomato", [255, 99, 71]),
    ("turquoise", [64, 224, 208]),
    ("violet", [238, 130, 238]),
    ("wheat", [245, 222, 179]),
    ("white", [255, 255, 255]),
    ("whitesmoke", [245, 245, 245]),
    ("yellow", [255, 255, 0]),
    ("yellowgreen", [154, 205, 50]),
];

fn font_tag_colour(tag: &str) -> Result<Option<Rgba>, String> {
    let lower = tag.to_ascii_lowercase();
    let Some(at) = lower.find("color=") else {
        return Ok(None);
    };
    let rest = tag[at + "color=".len()..].trim_start();
    let value = match rest.chars().next() {
        Some(quote @ ('"' | '\'')) => rest[1..].split(quote).next(),
        _ => rest.split(char::is_whitespace).next(),
    }
    .unwrap_or_default()
    .trim();
    let invalid = || {
        format!(
            "{value} is not a colour: write #rrggbb, #rrggbbaa, rgba(r,g,b,a) or a CSS colour name"
        )
    };
    if let Some(&(_, [r, g, b])) = NAMED_COLOURS
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(value))
    {
        return Ok(Some(Rgba {
            r,
            g,
            b,
            a: u8::MAX,
        }));
    }
    if let Some(inside) = value
        .to_ascii_lowercase()
        .strip_prefix("rgba(")
        .and_then(|rest| rest.strip_suffix(')').map(str::to_string))
    {
        let channels: Vec<u8> = inside
            .split(',')
            .map(|channel| channel.trim().parse::<u8>())
            .collect::<Result<_, _>>()
            .map_err(|_| invalid())?;
        let [r, g, b, a] = channels[..] else {
            return Err(invalid());
        };
        return Ok(Some(Rgba { r, g, b, a }));
    }
    // subrip editors write hex colours with no # and with ##, and ffmpeg and libsub read both
    Rgba::parse_hex(value.trim_start_matches('#'))
        .map(Some)
        .map_err(|_| invalid())
}

pub fn srt_text_with_tags(cue: &StyledCue) -> String {
    let mut text = String::new();
    if cue.align.is_some() || cue.valign.is_some() {
        let column = match cue.align.unwrap_or(HAlign::Center) {
            HAlign::Left => 1,
            HAlign::Center => 2,
            HAlign::Right => 3,
        };
        let row = match cue.valign.unwrap_or(VAlign::Bottom) {
            VAlign::Bottom => 0,
            VAlign::Middle => 3,
            VAlign::Top => 6,
        };
        let _ = write!(text, "{{\\an{}}}", column + row);
    }
    for run in &cue.runs {
        let mut closing = String::new();
        for (on, open, close) in [
            (run.bold, "<b>", "</b>"),
            (run.italic, "<i>", "</i>"),
            (run.underline, "<u>", "</u>"),
        ] {
            if on {
                text.push_str(open);
                closing.insert_str(0, close);
            }
        }
        if let Some(c) = run.color {
            let _ = write!(
                text,
                "<font color=\"#{:02x}{:02x}{:02x}{:02x}\">",
                c.r, c.g, c.b, c.a
            );
            closing.insert_str(0, "</font>");
        }
        text.push_str(&run.text);
        text.push_str(&closing);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::subtitle_formats::StyledRun;

    fn first_cue(text: &str) -> StyledCue {
        let srt = format!("1\n00:00:01,000 --> 00:00:02,000\n{text}\n");
        parse_srt_styled(&srt).unwrap().cues.remove(0)
    }

    fn styles(cue: &StyledCue) -> Vec<(&str, bool, bool, bool, Option<Rgba>)> {
        cue.runs
            .iter()
            .map(|run| {
                (
                    run.text.as_str(),
                    run.italic,
                    run.bold,
                    run.underline,
                    run.color,
                )
            })
            .collect()
    }

    #[test]
    fn html_and_brace_tags_become_run_styles() {
        let cue = first_cue("<I>lean</i> {b}heavy{/b} <u>line</U>");
        assert_eq!(
            styles(&cue),
            vec![
                ("lean", true, false, false, None),
                (" ", false, false, false, None),
                ("heavy", false, true, false, None),
                (" ", false, false, false, None),
                ("line", false, false, true, None),
            ]
        );
    }

    #[test]
    fn font_colours_nest_and_restore() {
        let cue = first_cue(
            "<font color=\"#ff0000\">red <font color='yellow'>yellow</font> red</font> plain",
        );
        let red = Some(Rgba {
            r: 255,
            g: 0,
            b: 0,
            a: 255,
        });
        let yellow = Some(Rgba {
            r: 255,
            g: 255,
            b: 0,
            a: 255,
        });
        let colours: Vec<(&str, Option<Rgba>)> = cue
            .runs
            .iter()
            .map(|run| (run.text.as_str(), run.color))
            .collect();
        assert_eq!(
            colours,
            vec![
                ("red ", red),
                ("yellow", yellow),
                (" red", red),
                (" plain", None)
            ]
        );
    }

    #[test]
    fn hex_colours_with_no_or_two_hashes_and_css_names_are_read() {
        let cue = first_cue(
            "<font color=\"00ff00\" size=9>a</font><font color=##0000FF>b</font><font size=24 color=brown>c</font>",
        );
        let colours: Vec<Option<(u8, u8, u8)>> = cue
            .runs
            .iter()
            .map(|run| run.color.map(|c| (c.r, c.g, c.b)))
            .collect();
        assert_eq!(
            colours,
            vec![Some((0, 255, 0)), Some((0, 0, 255)), Some((165, 42, 42))]
        );
    }

    #[test]
    fn an_unreadable_font_colour_is_refused() {
        let srt = "1\n00:00:01,000 --> 00:00:02,000\n<font color=\"bright\">x</font>\n";
        let error = parse_srt_styled(srt).unwrap_err().to_string();
        assert!(error.contains("bright is not a colour"), "{error}");
    }

    #[test]
    fn ass_position_tags_place_the_cue() {
        let cue = first_cue("{\\an8}top line");
        assert_eq!(cue.plain_text(), "top line");
        assert_eq!(cue.align, Some(HAlign::Center));
        assert_eq!(cue.valign, Some(VAlign::Top));
    }

    #[test]
    fn tagged_text_reads_back_as_the_same_cue() {
        let cue = StyledCue {
            align: Some(HAlign::Right),
            valign: Some(VAlign::Top),
            ..StyledCue::text(
                1000,
                2000,
                vec![
                    StyledRun {
                        text: "bold italic".into(),
                        italic: true,
                        bold: true,
                        underline: false,
                        color: Some(Rgba {
                            r: 0,
                            g: 255,
                            b: 255,
                            a: 255,
                        }),
                        font_scale: None,
                    },
                    StyledRun::plain(" plain"),
                ],
            )
        };
        let back = first_cue(&srt_text_with_tags(&cue));
        assert_eq!(back.runs, cue.runs);
        assert_eq!(back.align, cue.align);
        assert_eq!(back.valign, cue.valign);
    }
}
