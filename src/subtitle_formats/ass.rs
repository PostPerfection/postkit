//! ASS/SSA subtitle parser (dom#1462) and writer.
//!
//! Reads [V4+ Styles] / [V4 Styles] and [Events]: per-style italic, bold,
//! underline, colour, alignment, vertical margin and font size, and the inline
//! override tags \i \b \u \c \1c \1a \an \a \fs \pos \r. Override tags we do not
//! model are collected as warnings, never dropped silently and never fatal.

use std::collections::HashMap;
use std::fmt::Write as _;

use super::{HAlign, ParsedCues, Rgba, StyledCue, StyledRun, SubtitleError, VAlign};

// libass and the ASS spec use 288 when a script names no PlayResY
pub(crate) const DEFAULT_PLAY_RES_Y: f32 = 288.0;

const DEFAULT_STYLE: &str = "Default";

#[derive(Debug, Clone, Default)]
struct Style {
    italic: bool,
    bold: bool,
    underline: bool,
    color: Option<Rgba>,
    align: Option<HAlign>,
    valign: Option<VAlign>,
    margin_v: Option<f32>,
    font_size: Option<f32>,
}

/// Parse ASS/SSA text into styled cues.
pub fn parse_ass(content: &str) -> Result<ParsedCues, SubtitleError> {
    let mut section = String::new();
    let mut style_format: Vec<String> = Vec::new();
    let mut event_format: Vec<String> = Vec::new();
    let mut styles: HashMap<String, Style> = HashMap::new();
    let mut play_res_y = DEFAULT_PLAY_RES_Y;
    let mut dialogue_lines: Vec<String> = Vec::new();

    for raw in content.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].to_lowercase();
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim().to_lowercase();
        let value = value.trim();

        match section.as_str() {
            "script info" if key == "playresy" => {
                play_res_y = value
                    .parse()
                    .ok()
                    .filter(|height: &f32| *height > 0.0)
                    .ok_or_else(|| {
                        SubtitleError::Parse(format!("PlayResY {value} is not a height"))
                    })?;
            }
            "v4+ styles" | "v4 styles" | "v4+styles" => match key.as_str() {
                "format" => style_format = split_fields(value),
                "style" => {
                    let legacy_alignment = section == "v4 styles";
                    let (name, style) = parse_style(&style_format, value, legacy_alignment)?;
                    styles.insert(name, style);
                }
                _ => {}
            },
            "events" => match key.as_str() {
                "format" => event_format = split_fields(value),
                "dialogue" => dialogue_lines.push(value.to_string()),
                _ => {}
            },
            _ => {}
        }
    }

    if dialogue_lines.is_empty() && styles.is_empty() {
        return Err(SubtitleError::Parse(
            "no [Events] or [V4+ Styles] found; not an ASS/SSA file".into(),
        ));
    }

    let script = Script {
        styles: &styles,
        play_res_y,
        default_style_font_size: styles.get(DEFAULT_STYLE).and_then(|style| style.font_size),
    };
    let mut warnings = Vec::new();
    let mut cues = Vec::new();
    for value in &dialogue_lines {
        if let Some(cue) = parse_dialogue(&event_format, value, &script, &mut warnings)? {
            cues.push(cue);
        }
    }
    Ok(ParsedCues { cues, warnings })
}

struct Script<'a> {
    styles: &'a HashMap<String, Style>,
    play_res_y: f32,
    default_style_font_size: Option<f32>,
}

impl Script<'_> {
    fn style(&self, name: &str) -> Style {
        let name = name.trim().trim_start_matches('*');
        self.styles
            .get(name)
            .or_else(|| self.styles.get(DEFAULT_STYLE))
            .cloned()
            .unwrap_or_default()
    }
}

fn split_fields(value: &str) -> Vec<String> {
    value.split(',').map(|s| s.trim().to_lowercase()).collect()
}

fn field_index(format: &[String], name: &str) -> Option<usize> {
    format.iter().position(|f| f == name)
}

fn parse_style(
    format: &[String],
    value: &str,
    legacy_alignment: bool,
) -> Result<(String, Style), SubtitleError> {
    let fields: Vec<&str> = value.split(',').map(str::trim).collect();
    let get = |name: &str| -> Option<&str> {
        field_index(format, name).and_then(|i| fields.get(i).copied())
    };
    let name = get("name")
        .ok_or_else(|| SubtitleError::Parse(format!("style line has no Name: {value}")))?
        .to_string();
    let ass_bool = |s: Option<&str>| s.is_some_and(|v| !v.is_empty() && v != "0");
    let number = |field: &str| -> Result<Option<f32>, SubtitleError> {
        get(field)
            .map(|text| {
                text.parse::<f32>().map_err(|_| {
                    SubtitleError::Parse(format!("style {name}: {field} {text} is not a number"))
                })
            })
            .transpose()
    };
    let color = get("primarycolour")
        .map(|text| {
            parse_style_colour(text).ok_or_else(|| {
                SubtitleError::Parse(format!(
                    "style {name}: PrimaryColour {text} is not a colour"
                ))
            })
        })
        .transpose()?;
    let mut style = Style {
        italic: ass_bool(get("italic")),
        bold: ass_bool(get("bold")),
        underline: ass_bool(get("underline")),
        color,
        margin_v: number("marginv")?,
        font_size: number("fontsize")?,
        ..Default::default()
    };
    if let Some(a) = get("alignment").and_then(|v| v.parse::<u8>().ok()) {
        let (h, v) = if legacy_alignment {
            alignment_legacy(a)
        } else {
            alignment_an(a)
        };
        style.align = h;
        style.valign = v;
    }
    Ok((name, style))
}

// SSA v4 scripts may write a style colour as a decimal BGR integer
fn parse_style_colour(text: &str) -> Option<Rgba> {
    let trimmed = text.trim();
    if trimmed.starts_with('&') || trimmed.starts_with(['h', 'H']) {
        return parse_ass_color(trimmed);
    }
    let value: i64 = trimmed.parse().ok()?;
    rgba_from_abgr(u32::try_from(value & 0xFFFF_FFFF).ok()?)
}

/// Parse an ASS colour literal &HAABBGGRR (alpha 00 = opaque).
fn parse_ass_color(s: &str) -> Option<Rgba> {
    let hex = s
        .trim()
        .trim_start_matches('&')
        .trim_start_matches(['h', 'H'])
        .trim_end_matches('&');
    rgba_from_abgr(u32::from_str_radix(hex, 16).ok()?)
}

fn rgba_from_abgr(value: u32) -> Option<Rgba> {
    let [r, g, b, a] = value.to_le_bytes();
    Some(Rgba {
        r,
        g,
        b,
        a: u8::MAX - a,
    })
}

/// Map an \an numpad alignment (1-9) to horizontal + vertical anchors.
fn alignment_an(a: u8) -> (Option<HAlign>, Option<VAlign>) {
    if !(1..=9).contains(&a) {
        return (None, None);
    }
    let h = match a % 3 {
        1 => HAlign::Left,
        0 => HAlign::Right,
        _ => HAlign::Center,
    };
    let v = match (a - 1) / 3 {
        0 => VAlign::Bottom,
        1 => VAlign::Middle,
        _ => VAlign::Top,
    };
    (Some(h), Some(v))
}

// SSA v4 numbers alignments 1-3 along the bottom, 5-7 along the top and 9-11 through the middle
fn alignment_legacy(a: u8) -> (Option<HAlign>, Option<VAlign>) {
    let v = match a {
        1..=3 => VAlign::Bottom,
        5..=7 => VAlign::Top,
        9..=11 => VAlign::Middle,
        _ => return (None, None),
    };
    let h = match (a - 1) % 4 {
        0 => HAlign::Left,
        1 => HAlign::Center,
        _ => HAlign::Right,
    };
    (Some(h), Some(v))
}

fn parse_dialogue(
    format: &[String],
    value: &str,
    script: &Script,
    warnings: &mut Vec<String>,
) -> Result<Option<StyledCue>, SubtitleError> {
    let field = |name: &str| {
        field_index(format, name).ok_or_else(|| {
            SubtitleError::Parse(format!("the [Events] Format line has no {name} field"))
        })
    };
    let start_i = field("start")?;
    let end_i = field("end")?;
    let text_i = field("text")?;

    // text is the last field and may contain commas, so split with a cap
    let parts: Vec<&str> = value.splitn(format.len(), ',').collect();
    if parts.len() < format.len() {
        return Err(SubtitleError::Parse(format!(
            "Dialogue has {} fields where the Format line names {}: {value}",
            parts.len(),
            format.len()
        )));
    }
    let time = |index: usize| {
        let text = parts[index].trim();
        parse_ass_time(text)
            .ok_or_else(|| SubtitleError::Parse(format!("Dialogue time {text} is not H:MM:SS.cc")))
    };
    let start_ms = time(start_i)?;
    let end_ms = time(end_i)?;
    let base = field_index(format, "style")
        .map(|index| script.style(parts[index]))
        .unwrap_or_else(|| script.style(DEFAULT_STYLE));
    let event_margin_v = field_index(format, "marginv")
        .and_then(|index| parts[index].trim().parse::<f32>().ok())
        .filter(|margin| *margin > 0.0);

    let context = OverrideContext {
        base: &base,
        default_style_font_size: script.default_style_font_size,
    };
    let (runs, state) = parse_text(parts[text_i], &context, warnings);
    if runs.iter().all(|run| run.text.trim().is_empty()) {
        return Ok(None);
    }
    let valign = state.valign.or(base.valign);
    let margin = event_margin_v
        .or(base.margin_v)
        // a zero margin puts text on the frame edge, where screen masking cuts it off
        .filter(|margin| *margin > 0.0);
    let vposition = cue_vposition(valign, state.position_y, margin, script.play_res_y);
    Ok(Some(StyledCue {
        start_ms,
        end_ms,
        runs,
        align: state.align.or(base.align),
        valign,
        vposition,
        image: None,
        image_area: None,
    }))
}

pub(crate) fn cue_vposition(
    valign: Option<VAlign>,
    position_y: Option<f32>,
    margin: Option<f32>,
    play_res_y: f32,
) -> Option<f32> {
    let distance_from_top = position_y.map(|y| y / play_res_y * 100.0);
    let margin = margin.map(|margin| margin / play_res_y * 100.0);
    match valign.unwrap_or(VAlign::Bottom) {
        VAlign::Top => distance_from_top.or(margin),
        VAlign::Bottom => distance_from_top.map(|top| 100.0 - top).or(margin),
        VAlign::Middle => None,
    }
}

/// Parse ASS time "H:MM:SS.cc" to milliseconds.
fn parse_ass_time(t: &str) -> Option<u64> {
    let mut it = t.split(':');
    let h: u64 = it.next()?.trim().parse().ok()?;
    let m: u64 = it.next()?.trim().parse().ok()?;
    let sec = it.next()?.trim();
    if it.next().is_some() {
        return None;
    }
    let (s, cs) = sec.split_once('.').unwrap_or((sec, "0"));
    let s: u64 = s.parse().ok()?;
    // centiseconds, pad/truncate to hundredths
    let cs: u64 = format!("{cs:0<2}")[..2].parse().ok()?;
    Some(((h * 3600 + m * 60 + s) * 1000) + cs * 10)
}

pub(crate) struct OverrideContext<'a> {
    base: &'a Style,
    default_style_font_size: Option<f32>,
}

impl OverrideContext<'static> {
    // SRT files carry ASS override blocks with no script around them
    pub(crate) fn without_script() -> Self {
        static PLAIN: Style = Style {
            italic: false,
            bold: false,
            underline: false,
            color: None,
            align: None,
            valign: None,
            margin_v: None,
            font_size: None,
        };
        OverrideContext {
            base: &PLAIN,
            default_style_font_size: None,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct OverrideState {
    pub(crate) italic: bool,
    pub(crate) bold: bool,
    pub(crate) underline: bool,
    pub(crate) color: Option<Rgba>,
    pub(crate) font_scale: Option<f32>,
    pub(crate) align: Option<HAlign>,
    pub(crate) valign: Option<VAlign>,
    pub(crate) position_y: Option<f32>,
}

impl OverrideState {
    pub(crate) fn new(context: &OverrideContext) -> Self {
        let base = context.base;
        OverrideState {
            italic: base.italic,
            bold: base.bold,
            underline: base.underline,
            color: base.color,
            font_scale: None,
            align: None,
            valign: None,
            position_y: None,
        }
    }

    pub(crate) fn run(&self, text: String) -> StyledRun {
        StyledRun {
            text,
            italic: self.italic,
            bold: self.bold,
            underline: self.underline,
            color: self.color,
            font_scale: self.font_scale,
        }
    }

    fn reset_style(&mut self, context: &OverrideContext) {
        let base = context.base;
        self.italic = base.italic;
        self.bold = base.bold;
        self.underline = base.underline;
        self.color = base.color;
        self.font_scale = None;
    }
}

/// Split dialogue text into styled runs, applying inline overrides.
fn parse_text(
    text: &str,
    context: &OverrideContext,
    warnings: &mut Vec<String>,
) -> (Vec<StyledRun>, OverrideState) {
    let mut state = OverrideState::new(context);
    let mut runs: Vec<StyledRun> = Vec::new();
    let mut current = String::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        match chars[i] {
            '{' => {
                let close = chars[i..].iter().position(|&c| c == '}').map(|p| i + p);
                let Some(close) = close else {
                    // no closing brace: treat rest as literal
                    current.extend(&chars[i..]);
                    break;
                };
                if !current.is_empty() {
                    runs.push(state.run(std::mem::take(&mut current)));
                }
                let block: String = chars[i + 1..close].iter().collect();
                apply_overrides(&block, &mut state, context, warnings);
                i = close + 1;
            }
            '\\' if i + 1 < chars.len() && matches!(chars[i + 1], 'N' | 'n') => {
                current.push('\n');
                i += 2;
            }
            '\\' if i + 1 < chars.len() && chars[i + 1] == 'h' => {
                current.push(' ');
                i += 2;
            }
            c => {
                current.push(c);
                i += 1;
            }
        }
    }
    if !current.is_empty() {
        runs.push(state.run(current));
    }
    (runs, state)
}

/// Apply the tags inside one override block, mutating the running style.
pub(crate) fn apply_overrides(
    block: &str,
    state: &mut OverrideState,
    context: &OverrideContext,
    warnings: &mut Vec<String>,
) {
    for token in block.split('\\').skip(1) {
        let token = token.trim();
        if token.is_empty() || apply_override(token, state, context) {
            continue;
        }
        let name: String = token
            .chars()
            .take_while(|c| c.is_alphanumeric() && !c.is_ascii_digit() || *c == '1')
            .collect();
        let warning = format!("\\{}", if name.is_empty() { token } else { &name });
        if !warnings.contains(&warning) {
            warnings.push(warning);
        }
    }
}

fn flag(rest: &str) -> Option<bool> {
    match rest {
        "0" => Some(false),
        "1" => Some(true),
        _ => None,
    }
}

// true when the tag was understood
fn apply_override(token: &str, state: &mut OverrideState, context: &OverrideContext) -> bool {
    if let Some(rest) = token.strip_prefix("an") {
        let Ok(a) = rest.parse::<u8>() else {
            return false;
        };
        (state.align, state.valign) = alignment_an(a);
        return true;
    }
    if let Some(rest) = token.strip_prefix('a')
        && let Ok(a) = rest.parse::<u8>()
    {
        (state.align, state.valign) = alignment_legacy(a);
        return true;
    }
    if let Some(on) = token.strip_prefix('i').and_then(flag) {
        state.italic = on;
        return true;
    }
    if let Some(on) = token.strip_prefix('u').and_then(flag) {
        state.underline = on;
        return true;
    }
    if let Some(rest) = token.strip_prefix('b')
        && let Ok(weight) = rest.parse::<u32>()
    {
        // \b1/\b0 toggle bold; \b<weight> also sets bold (>0)
        state.bold = weight > 0;
        return true;
    }
    if let Some(rest) = token.strip_prefix("1c").or_else(|| token.strip_prefix('c'))
        && (rest.is_empty() || rest.starts_with('&'))
    {
        if rest.is_empty() {
            state.color = context.base.color;
            return true;
        }
        let Some(colour) = parse_ass_color(rest) else {
            return false;
        };
        // \c carries no alpha, so the alpha in effect stays
        let alpha = state.color.map_or(u8::MAX, |current| current.a);
        state.color = Some(Rgba { a: alpha, ..colour });
        return true;
    }
    if let Some(rest) = token
        .strip_prefix("1a")
        .or_else(|| token.strip_prefix("alpha"))
        && rest.starts_with('&')
        && let Some(current) = state.color
    {
        let Some(alpha) = parse_ass_color(rest) else {
            return false;
        };
        // the alpha byte arrives in the red slot of the parsed literal
        state.color = Some(Rgba {
            a: u8::MAX - alpha.r,
            ..current
        });
        return true;
    }
    if let Some(rest) = token.strip_prefix("fs")
        && let Ok(size) = rest.parse::<f32>()
        && let Some(base) = context.default_style_font_size
    {
        state.font_scale = (size != base).then_some(size / base);
        return true;
    }
    if let Some(rest) = token.strip_prefix("pos(")
        && let Some((_, y)) = rest.trim_end_matches(')').split_once(',')
        && let Ok(y) = y.trim().parse::<f32>()
    {
        state.position_y = Some(y);
        return true;
    }
    if token == "r" {
        state.reset_style(context);
        return true;
    }
    false
}

const WRITTEN_PLAY_RES_Y: f32 = 1080.0;
const WRITTEN_PLAY_RES_X: f32 = 1920.0;
const WRITTEN_FONT_SIZE: f32 = 54.0;

pub fn format_ass(cues: &[StyledCue]) -> Result<String, SubtitleError> {
    let mut text = format!(
        "[Script Info]\nScriptType: v4.00+\nPlayResX: {WRITTEN_PLAY_RES_X}\nPlayResY: {WRITTEN_PLAY_RES_Y}\n\n\
         [V4+ Styles]\nFormat: Name, Fontname, Fontsize, Bold, Italic, Underline, Alignment, MarginL, MarginR, MarginV\n\
         Style: {DEFAULT_STYLE},Arial,{WRITTEN_FONT_SIZE},0,0,0,2,0,0,0\n\n\
         [Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n"
    );
    for cue in cues {
        if let Some(image) = &cue.image {
            return Err(SubtitleError::Parse(format!(
                "{} is a bitmap subtitle, which ASS cannot carry",
                image.display()
            )));
        }
        let margin_v = match (cue.valign, cue.vposition) {
            (Some(VAlign::Middle), _) | (_, None) => 0,
            (_, Some(percent)) => (percent / 100.0 * WRITTEN_PLAY_RES_Y).round() as u32,
        };
        let _ = writeln!(
            text,
            "Dialogue: 0,{},{},{DEFAULT_STYLE},,0,0,{margin_v},,{}",
            ass_time(cue.start_ms),
            ass_time(cue.end_ms),
            ass_event_text(cue)?
        );
    }
    Ok(text)
}

// times round up to the centisecond, so a cue on a frame boundary stays on its frame
fn ass_time(milliseconds: u64) -> String {
    let centiseconds = milliseconds.div_ceil(10);
    format!(
        "{}:{:02}:{:02}.{:02}",
        centiseconds / 360_000,
        centiseconds / 6000 % 60,
        centiseconds / 100 % 60,
        centiseconds % 100
    )
}

fn ass_event_text(cue: &StyledCue) -> Result<String, SubtitleError> {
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
        if run.text.contains(['{', '}']) {
            return Err(SubtitleError::Parse(format!(
                "\"{}\" has a brace, which ASS reads as the start of a tag",
                run.text
            )));
        }
        let colour = run.color.map_or_else(
            || "\\c".to_string(),
            |c| {
                format!(
                    "\\c&H{:02X}{:02X}{:02X}&\\1a&H{:02X}&",
                    c.b,
                    c.g,
                    c.r,
                    u8::MAX - c.a
                )
            },
        );
        let size = run.font_scale.unwrap_or(1.0) * WRITTEN_FONT_SIZE;
        let _ = write!(
            text,
            "{{\\i{}\\b{}\\u{}{colour}\\fs{size}}}{}",
            u8::from(run.italic),
            u8::from(run.bold),
            u8::from(run.underline),
            run.text.replace('\n', "\\N")
        );
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
[Script Info]
Title: test
PlayResY: 1000

[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, Bold, Italic, Underline, Alignment, MarginV
Style: Default,Arial,40,&H00FF0000,0,-1,0,2,50
Style: Top,Arial,20,&H00FFFFFF,0,0,0,8,100

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
Dialogue: 0,0:00:01.00,0:00:03.50,Default,,0,0,0,,plain {\\b1}bold{\\b0} again
Dialogue: 0,0:00:04.00,0:00:05.00,Top,,0,0,0,,{\\an9}{\\pos(10,200)}corner\\N{\\blur2}second
";

    #[test]
    fn ass_parses_styles_and_inline_overrides() {
        let parsed = parse_ass(SAMPLE).unwrap();
        assert_eq!(parsed.cues.len(), 2);

        let c0 = &parsed.cues[0];
        assert_eq!(c0.start_ms, 1000);
        assert_eq!(c0.end_ms, 3500);
        // base style Default is italic (-1); the middle run also carries bold
        assert!(c0.runs.iter().all(|r| r.italic));
        assert!(c0.runs.iter().any(|r| r.bold && r.text == "bold"));
        assert_eq!(c0.plain_text(), "plain bold again");
        // MarginV 50 of PlayResY 1000
        assert_eq!(c0.vposition, Some(5.0));

        let c1 = &parsed.cues[1];
        assert_eq!(c1.align, Some(HAlign::Right));
        assert_eq!(c1.valign, Some(VAlign::Top));
        assert_eq!(c1.plain_text(), "corner\nsecond");
        assert_eq!(c1.vposition, Some(20.0));
        assert_eq!(c1.runs[0].font_scale, None);
    }

    #[test]
    fn ass_collects_unsupported_tags_as_warnings() {
        let parsed = parse_ass(SAMPLE).unwrap();
        assert_eq!(parsed.warnings, vec!["\\blur".to_string()]);
    }

    #[test]
    fn ass_rejects_non_ass_input() {
        let err = parse_ass("just some random text\nno sections here");
        assert!(matches!(err, Err(SubtitleError::Parse(_))));
    }

    #[test]
    fn ass_time_parses_centiseconds() {
        assert_eq!(parse_ass_time("0:00:01.00"), Some(1000));
        assert_eq!(parse_ass_time("1:02:03.45"), Some(3723450));
    }

    fn events(styles: &str, text: &str) -> String {
        format!(
            "[V4+ Styles]\nFormat: Name, Fontsize, PrimaryColour, Alignment\n{styles}\n\n\
             [Events]\nFormat: Layer, Start, End, Style, Text\nDialogue: 0,0:00:01.00,0:00:02.00,{text}\n"
        )
    }

    #[test]
    fn colour_overrides_set_and_reset_the_run_colour() {
        let script = events(
            "Style: Default,40,&H00FFFFFF,2",
            "Default,{\\c&H0000FF&}red{\\1c&H00FF00&\\1a&H80&}green{\\c}white",
        );
        let cue = &parse_ass(&script).unwrap().cues[0];
        let colours: Vec<Option<Rgba>> = cue.runs.iter().map(|run| run.color).collect();
        let rgba = |r, g, b, a| Some(Rgba { r, g, b, a });
        assert_eq!(
            colours,
            vec![
                rgba(255, 0, 0, 255),
                rgba(0, 255, 0, 127),
                rgba(255, 255, 255, 255)
            ]
        );
    }

    #[test]
    fn ssa_v4_decimal_colours_and_legacy_alignment_read_as_written() {
        let script = "[V4 Styles]\nFormat: Name, Fontsize, PrimaryColour, Alignment\n\
                      Style: Default,40,65535,6\n\n\
                      [Events]\nFormat: Marked, Start, End, Style, Text\n\
                      Dialogue: Marked=0,0:00:01.00,0:00:02.00,Default,top centre\n";
        let cue = &parse_ass(script).unwrap().cues[0];
        // 65535 is BGR 00FFFF, so yellow
        assert_eq!(
            cue.runs[0].color,
            Some(Rgba {
                r: 255,
                g: 255,
                b: 0,
                a: 255
            })
        );
        assert_eq!(cue.align, Some(HAlign::Center));
        assert_eq!(cue.valign, Some(VAlign::Top));
    }

    #[test]
    fn unknown_styles_fall_back_to_default_and_sizes_are_relative_to_it() {
        let script = events(
            "Style: Default,40,&H00FFFFFF,8\nStyle: Small,20,&H00FFFFFF,2",
            "*Missing,{\\fs60}big{\\r}normal",
        );
        let cue = &parse_ass(&script).unwrap().cues[0];
        assert_eq!(cue.valign, Some(VAlign::Top));
        assert_eq!(cue.runs[0].font_scale, Some(1.5));
        assert_eq!(cue.runs[1].font_scale, None);
    }

    #[test]
    fn written_ass_reads_back_with_its_styling_and_placement() {
        let cue = StyledCue {
            start_ms: 1042,
            end_ms: 2500,
            runs: vec![
                StyledRun {
                    text: "one\n".into(),
                    italic: true,
                    bold: false,
                    underline: true,
                    color: Some(Rgba {
                        r: 255,
                        g: 255,
                        b: 0,
                        a: 255,
                    }),
                    font_scale: Some(0.5),
                },
                StyledRun::plain("two"),
            ],
            align: Some(HAlign::Left),
            valign: Some(VAlign::Top),
            vposition: Some(10.0),
            image: None,
            image_area: None,
        };
        let read = parse_ass(&format_ass(std::slice::from_ref(&cue)).unwrap()).unwrap();
        assert_eq!(read.warnings, Vec::<String>::new());
        let back = &read.cues[0];
        assert_eq!(back.start_ms, 1050);
        assert_eq!(back.end_ms, 2500);
        assert_eq!(back.runs, cue.runs);
        assert_eq!(back.align, cue.align);
        assert_eq!(back.valign, cue.valign);
        assert!((back.vposition.unwrap() - 10.0).abs() < 0.001, "{back:?}");
    }
}
