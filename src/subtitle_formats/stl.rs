use ebustl_parser::{Color, Justification, OpenControl, TeletextControl, TextElement, Time};

use super::{HAlign, Rgba, StyledCue, StyledRun, SubtitleError, VAlign};

pub fn parse_stl(buffer: &[u8]) -> Result<Vec<StyledCue>, SubtitleError> {
    let mut bytes = buffer.to_vec();
    let film_frames_per_second = accept_what_libsub_accepts(&mut bytes);
    let mut input = bytes.as_slice();
    let stl = ebustl_parser::parser::parse_stl_from_slice(&mut input).map_err(|error| {
        let error = ebustl_parser::ParseError::from(error);
        SubtitleError::Parse(format!("not an EBU STL (Tech 3264) file: {error}"))
    })?;
    let disk_format = stl.gsi.disk_format_code();
    let frames_per_second = film_frames_per_second.unwrap_or(disk_format.fps() as u64);
    let max_rows = stl.gsi.max_number_of_rows();

    let mut cues = Vec::new();
    for subtitle in stl.subtitles() {
        if subtitle.is_comment() {
            continue;
        }
        let invalid = |error: String| {
            SubtitleError::Parse(format!(
                "EBU STL subtitle {}: {error}",
                subtitle.subtitle_number()
            ))
        };
        let header = subtitle.header_block();
        let start = header
            .time_code_in(disk_format)
            .map_err(|error| invalid(error.to_string()))?;
        let end = header
            .time_code_out(disk_format)
            .map_err(|error| invalid(error.to_string()))?;
        let justification = header
            .justification()
            .map_err(|error| invalid(error.to_string()))?;
        let elements = subtitle.text_elements();
        let runs = styled_runs(&elements);
        if runs.is_empty() {
            continue;
        }
        let (valign, vposition) = vertical_placement(
            header.vertical_position(),
            rows_spanned(&elements),
            max_rows,
        );
        cues.push(StyledCue {
            align: horizontal_alignment(justification),
            valign,
            vposition,
            ..StyledCue::text(
                milliseconds(&start, frames_per_second),
                milliseconds(&end, frames_per_second),
                runs,
            )
        });
    }
    if cues.is_empty() {
        return Err(SubtitleError::Parse("no EBU STL subtitles found".into()));
    }
    Ok(cues)
}

const GSI_BYTES: usize = 1024;
const CODE_PAGE: std::ops::Range<usize> = 0..3;
const DISK_FORMAT: std::ops::Range<usize> = 3..11;
const DISPLAY_STANDARD: usize = 11;
const CHARACTER_CODE_TABLE: std::ops::Range<usize> = 12..14;
const TIME_CODE_STATUS: usize = 255;

// libsub, and so DCP-o-matic, reads files with these header values, which Tech 3264 does not
// list or ebustl-parser refuses: the film rates, and unknown code page, display standard,
// character table and time code status codes, with the character table read as ISO 6937
fn accept_what_libsub_accepts(bytes: &mut [u8]) -> Option<u64> {
    if bytes.len() < GSI_BYTES {
        return None;
    }
    if !matches!(
        &bytes[CODE_PAGE],
        b"437" | b"850" | b"860" | b"863" | b"865" | b"   "
    ) {
        bytes[CODE_PAGE].copy_from_slice(b"850");
    }
    if !matches!(bytes[DISPLAY_STANDARD], b' ' | b'0' | b'1' | b'2') {
        bytes[DISPLAY_STANDARD] = b' ';
    }
    if !matches!(
        &bytes[CHARACTER_CODE_TABLE],
        b"00" | b"01" | b"02" | b"03" | b"04"
    ) {
        bytes[CHARACTER_CODE_TABLE].copy_from_slice(b"00");
    }
    if !matches!(bytes[TIME_CODE_STATUS], b' ' | b'0' | b'1') {
        bytes[TIME_CODE_STATUS] = b'1';
    }
    // STL23.01 time codes count 24 frames a second like STL24.01, at 23.976 frames a second
    if matches!(&bytes[DISK_FORMAT], b"STL23.01" | b"STL24.01") {
        bytes[DISK_FORMAT].copy_from_slice(b"STL25.01");
        return Some(24);
    }
    None
}

fn milliseconds(time: &Time, frames_per_second: u64) -> u64 {
    let seconds =
        u64::from(time.hours) * 3600 + u64::from(time.minutes) * 60 + u64::from(time.seconds);
    seconds * 1000 + (u64::from(time.frames) * 1000 + frames_per_second / 2) / frames_per_second
}

fn horizontal_alignment(justification: Justification) -> Option<HAlign> {
    match justification {
        // Tech 3264 places these rows by the spaces in the text, which trimming removes
        Justification::Unchanged => None,
        Justification::Left => Some(HAlign::Left),
        Justification::Centered => Some(HAlign::Center),
        Justification::Right => Some(HAlign::Right),
    }
}

fn rows_spanned(elements: &[TextElement]) -> u16 {
    let visible = |element: &TextElement| matches!(element, TextElement::Text(text) if !text.trim().is_empty());
    let Some(first) = elements.iter().position(visible) else {
        return 0;
    };
    let last = elements.iter().rposition(visible).unwrap_or(first);
    elements[first..last]
        .iter()
        .filter(|element| matches!(element, TextElement::NewLine))
        .count() as u16
}

fn vertical_placement(
    first_row: u8,
    rows_spanned: u16,
    max_rows: u16,
) -> (Option<VAlign>, Option<f32>) {
    // stl files may leave the row count (MNR) blank, and then the row number has no scale
    if max_rows == 0 {
        return (None, None);
    }
    // EBU Tech 3360 sizes a row at a twelfth of the safe area when MNR is 99, as libsub does
    let rows = if max_rows == 99 { 12 } else { max_rows };
    let first = u16::from(first_row);
    let percent = |rows_from_edge: u16| f32::from(rows_from_edge) / f32::from(rows) * 100.0;
    if first * 2 < rows {
        return (Some(VAlign::Top), Some(percent(first)));
    }
    let rows_below = rows.saturating_sub(first + rows_spanned);
    (Some(VAlign::Bottom), Some(percent(rows_below)))
}

fn styled_runs(elements: &[TextElement]) -> Vec<StyledRun> {
    let mut lines = Vec::new();
    let mut line: Vec<StyledRun> = Vec::new();
    let mut style = StyledRun::plain("");
    for element in elements {
        match element {
            TextElement::Text(text) => push_text(&mut line, text, &style),
            // teletext control codes take up one character cell on screen, and a
            // colour code takes effect from the cell after it
            TextElement::Teletext(TeletextControl::AlphaColor(colour)) => {
                push_text(&mut line, " ", &style);
                style.color = teletext_colour(*colour);
            }
            TextElement::Teletext(_) => push_text(&mut line, " ", &style),
            TextElement::Open(OpenControl::ItalicsOn) => style.italic = true,
            TextElement::Open(OpenControl::ItalicsOff) => style.italic = false,
            TextElement::Open(OpenControl::UnderlineOn) => style.underline = true,
            TextElement::Open(OpenControl::UnderlineOff) => style.underline = false,
            TextElement::Open(OpenControl::BoxingOn | OpenControl::BoxingOff)
            | TextElement::Reserved(_) => {}
            TextElement::NewLine => {
                lines.push(std::mem::take(&mut line));
                // teletext rows start in white
                style.color = None;
            }
        }
    }
    lines.push(line);

    let mut runs: Vec<StyledRun> = Vec::new();
    // teletext double height rows are followed by an empty row
    for line in lines.into_iter().filter_map(trimmed_line) {
        if let Some(previous) = runs.last_mut() {
            previous.text.push('\n');
        }
        runs.extend(line);
    }
    runs
}

fn teletext_colour(colour: Color) -> Option<Rgba> {
    let opaque = |r, g, b| {
        Some(Rgba {
            r,
            g,
            b,
            a: u8::MAX,
        })
    };
    match colour {
        // white is the colour teletext text has with no colour code
        Color::White => None,
        Color::Black => opaque(0, 0, 0),
        Color::Red => opaque(255, 0, 0),
        Color::Green => opaque(0, 255, 0),
        Color::Yellow => opaque(255, 255, 0),
        Color::Blue => opaque(0, 0, 255),
        Color::Magenta => opaque(255, 0, 255),
        Color::Cyan => opaque(0, 255, 255),
    }
}

fn push_text(line: &mut Vec<StyledRun>, text: &str, style: &StyledRun) {
    if let Some(last) = line.last_mut()
        && last.italic == style.italic
        && last.underline == style.underline
        && last.color == style.color
    {
        last.text.push_str(text);
        return;
    }
    line.push(StyledRun {
        text: text.to_string(),
        ..style.clone()
    });
}

fn trimmed_line(mut line: Vec<StyledRun>) -> Option<Vec<StyledRun>> {
    while line.first().is_some_and(|run| run.text.trim().is_empty()) {
        line.remove(0);
    }
    while line.last().is_some_and(|run| run.text.trim().is_empty()) {
        line.pop();
    }
    let first = line.first_mut()?;
    first.text = first.text.trim_start().to_string();
    let last = line.last_mut()?;
    last.text = last.text.trim_end().to_string();
    Some(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GSI_BYTES: usize = 1024;
    const TTI_BYTES: usize = 128;
    const TEXT_FIELD_BYTES: usize = 112;
    const UNUSED_SPACE: u8 = 0x8F;
    const LAST_BLOCK: u8 = 0xFF;
    const JUSTIFY_CENTRE: u8 = 2;
    const JUSTIFY_LEFT: u8 = 1;
    const TELETEXT_ROWS: &[u8; 2] = b"23";

    // a GSI block laid out per Tech 3264: code page 850, the disk format code,
    // level 1 teletext, ISO 6937 Latin text, and the row count at bytes 253-254
    fn gsi(disk_format: &[u8; 8], rows: &[u8; 2]) -> Vec<u8> {
        let mut block = vec![b' '; GSI_BYTES];
        block[0..3].copy_from_slice(b"850");
        block[3..11].copy_from_slice(disk_format);
        block[11] = b'1';
        block[12..14].copy_from_slice(b"00");
        block[253..255].copy_from_slice(rows);
        block
    }

    struct Block<'a> {
        subtitle_number: u16,
        extension: u8,
        time_in: [u8; 4],
        time_out: [u8; 4],
        row: u8,
        justification: u8,
        comment: bool,
        text: &'a [u8],
    }

    fn tti(block: &Block) -> Vec<u8> {
        let mut bytes = vec![0u8];
        bytes.extend_from_slice(&block.subtitle_number.to_le_bytes());
        bytes.push(block.extension);
        bytes.push(0);
        bytes.extend_from_slice(&block.time_in);
        bytes.extend_from_slice(&block.time_out);
        bytes.push(block.row);
        bytes.push(block.justification);
        bytes.push(u8::from(block.comment));
        bytes.extend_from_slice(block.text);
        bytes.resize(TTI_BYTES, UNUSED_SPACE);
        assert!(block.text.len() <= TEXT_FIELD_BYTES);
        bytes
    }

    fn stl(disk_format: &[u8; 8], blocks: &[Block]) -> Vec<u8> {
        let mut file = gsi(disk_format, TELETEXT_ROWS);
        for block in blocks {
            file.extend(tti(block));
        }
        file
    }

    fn block(subtitle_number: u16, text: &[u8]) -> Block<'_> {
        Block {
            subtitle_number,
            extension: LAST_BLOCK,
            time_in: [10, 0, 1, 5],
            time_out: [10, 0, 3, 0],
            row: 21,
            justification: JUSTIFY_CENTRE,
            comment: false,
            text,
        }
    }

    #[test]
    fn timecodes_are_kept_as_written_and_styles_and_accents_decode() {
        // 0xC2 is the ISO 6937 acute accent, written before the letter it sits on
        let file = stl(b"STL25.01", &[block(1, b"\x80Caf\xC2e\x81 ouvert")]);
        let cues = parse_stl(&file).unwrap();
        assert_eq!(cues.len(), 1);
        let cue = &cues[0];
        assert_eq!(cue.start_ms, 36_001_200);
        assert_eq!(cue.end_ms, 36_003_000);
        assert_eq!(cue.runs.len(), 2);
        assert_eq!(cue.runs[0].text, "Café");
        assert!(cue.runs[0].italic);
        assert_eq!(cue.runs[1].text, " ouvert");
        assert!(!cue.runs[1].italic);
        assert_eq!(cue.align, Some(HAlign::Center));
        assert_eq!(cue.valign, Some(VAlign::Bottom));
        // row 21 of 23, so two rows below it
        assert!((cue.vposition.unwrap() - 2.0 / 23.0 * 100.0).abs() < 1e-4);
    }

    #[test]
    fn film_rate_and_ninety_nine_row_files_read_as_libsub_reads_them() {
        let mut double_height = block(1, b"Hello\x8A\x8Aworld");
        double_height.time_in = [0, 0, 1, 12];
        double_height.row = 8;
        let mut file = gsi(b"STL24.01", b"99");
        file[12..14].copy_from_slice(b"  ");
        file.extend(tti(&double_height));
        let cue = &parse_stl(&file).unwrap()[0];
        assert_eq!(cue.start_ms, 1500);
        assert_eq!(cue.plain_text(), "Hello\nworld");
        assert_eq!(cue.valign, Some(VAlign::Bottom));
        // rows 8 to 10 of the twelve libsub uses for MNR 99, so two rows below
        assert!((cue.vposition.unwrap() - 2.0 / 12.0 * 100.0).abs() < 1e-4);
    }

    #[test]
    fn teletext_rows_lose_their_padding_and_control_codes() {
        let text = b"\x0D\x07\x0B\x0B  Top line\x0A\x0A\x8A\x8A\x0D\x07\x0B\x0BSecond\x0A\x0A";
        let mut top = block(1, text);
        top.row = 1;
        top.justification = JUSTIFY_LEFT;
        let cues = parse_stl(&stl(b"STL25.01", &[top])).unwrap();
        assert_eq!(cues[0].plain_text(), "Top line\nSecond");
        assert_eq!(cues[0].valign, Some(VAlign::Top));
        assert_eq!(cues[0].align, Some(HAlign::Left));
    }

    #[test]
    fn teletext_colours_colour_their_runs_until_the_row_ends() {
        let text = b"\x03Yellow speaker\x07 and white\x8A\x06Cyan\x8ANext row";
        let cues = parse_stl(&stl(b"STL25.01", &[block(1, text)])).unwrap();
        let yellow = Some(Rgba {
            r: 255,
            g: 255,
            b: 0,
            a: 255,
        });
        let cyan = Some(Rgba {
            r: 0,
            g: 255,
            b: 255,
            a: 255,
        });
        let runs: Vec<(&str, Option<Rgba>)> = cues[0]
            .runs
            .iter()
            .map(|run| (run.text.as_str(), run.color))
            .collect();
        assert_eq!(
            runs,
            vec![
                ("Yellow speaker ", yellow),
                (" and white\n", None),
                ("Cyan\n", cyan),
                ("Next row", None),
            ]
        );
    }

    #[test]
    fn extension_blocks_join_and_comments_are_left_out() {
        let mut first_half = block(1, b"Hello ");
        first_half.extension = 0;
        let second_half = block(1, b"world");
        let mut comment = block(2, b"note to the editor");
        comment.comment = true;
        let mut late = block(3, b"Later");
        late.time_in = [0, 0, 1, 15];
        let cues = parse_stl(&stl(b"STL30.01", &[first_half, second_half, comment, late])).unwrap();
        assert_eq!(cues.len(), 2);
        assert_eq!(cues[0].plain_text(), "Hello world");
        assert_eq!(cues[1].plain_text(), "Later");
        assert_eq!(cues[1].start_ms, 1500);
    }

    #[test]
    fn a_text_stl_file_is_refused_as_not_ebu() {
        let spruce = b"00:00:01:00 , 00:00:02:00 , Hello\r\n".repeat(40);
        let error = parse_stl(&spruce).unwrap_err().to_string();
        assert!(error.contains("not an EBU STL"), "{error}");
    }
}
