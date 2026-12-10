use chardetng::{EncodingDetector, Iso2022JpDetection, Utf8Detection};
use encoding_rs::Encoding;

use super::SubtitleError;

pub fn decode_subtitle_text(bytes: &[u8]) -> Result<String, SubtitleError> {
    let (encoding, bom_length) = match Encoding::for_bom(bytes) {
        Some(found) => found,
        None => (detected_encoding(bytes), 0),
    };
    let (text, had_errors) = encoding.decode_without_bom_handling(&bytes[bom_length..]);
    if had_errors {
        return Err(SubtitleError::Parse(format!(
            "the text does not decode as {}, the encoding it looks like",
            encoding.name()
        )));
    }
    Ok(normalised(&text))
}

fn detected_encoding(bytes: &[u8]) -> &'static Encoding {
    if std::str::from_utf8(bytes).is_ok() {
        return encoding_rs::UTF_8;
    }
    let mut detector = EncodingDetector::new(Iso2022JpDetection::Deny);
    detector.feed(bytes, true);
    detector.guess(None, Utf8Detection::Allow)
}

fn normalised(text: &str) -> String {
    // files saved through a CRLF conversion twice end lines with CR CR LF, which ffmpeg reads as one line end
    let text = text.replace("\r\r\n", "\n").replace("\r\n", "\n");
    // U+2028 is a line separator some subtitle editors write in place of a newline
    let text = text.replace(['\r', '\u{2028}'], "\n");
    // byte order marks turn up mid-file in joined files, and U+202B shows as a missing glyph in some cinema fonts
    text.replace(['\u{feff}', '\u{202b}'], "")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cr_cr_lf_is_one_line_end() {
        let decoded =
            decode_subtitle_text(b"1\r\r\n00:00:01,000 --> 00:00:02,000\r\r\nhi\r\r\n").unwrap();
        assert_eq!(decoded, "1\n00:00:01,000 --> 00:00:02,000\nhi\n");
    }

    #[test]
    fn byte_order_marks_pick_utf8_and_utf16() {
        assert_eq!(
            decode_subtitle_text(b"\xEF\xBB\xBFcaf\xC3\xA9").unwrap(),
            "café"
        );
        let utf16: Vec<u8> = [0xFF, 0xFE]
            .into_iter()
            .chain("café".encode_utf16().flat_map(u16::to_le_bytes))
            .collect();
        assert_eq!(decode_subtitle_text(&utf16).unwrap(), "café");
    }

    #[test]
    fn windows_1252_text_is_detected() {
        let text = b"1\r\n00:00:01,000 --> 00:00:02,000\r\nC'est d\xE9j\xE0 l'\xE9t\xE9, tr\xE8s s\xFBr.\r\n";
        let decoded = decode_subtitle_text(text).unwrap();
        assert!(decoded.contains("C'est déjà l'été, très sûr."), "{decoded}");
        assert!(!decoded.contains('\r'));
    }

    #[test]
    fn carriage_returns_line_separators_and_stray_marks_become_plain_lines() {
        let decoded =
            decode_subtitle_text("one\rtwo\u{2028}three\n\u{feff}four \u{202b}five".as_bytes())
                .unwrap();
        assert_eq!(decoded, "one\ntwo\nthree\nfour five");
    }
}
