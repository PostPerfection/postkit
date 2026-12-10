//! Font subsetting to a set of code points (dom#1023).
//!
//! Strips unused glyphs so an embedded subtitle font fits the SMPTE/interop
//! 640 KB limit (the TI "font compressor" equivalent). allsorts subsets into a
//! usable standalone OpenType font (keeps cmap), unlike PDF-only subsetters.

use allsorts::binary::read::ReadScope;
use allsorts::font::{Font, MatchingPresentation};
use allsorts::font_data::FontData;
use allsorts::subset::{CmapTarget, SubsetProfile, subset};
use std::collections::BTreeSet;

use thiserror::Error;

use crate::subtitle_formats::StyledCue;

#[derive(Debug, Error)]
pub enum FontSubsetError {
    #[error("font parse error: {0}")]
    Parse(String),
    #[error("no requested character is present in the font")]
    NoGlyphs,
    #[error("subset failed: {0}")]
    Subset(String),
}

/// Subset a TTF/OTF font to the glyphs needed for `chars`.
///
/// Returns a standalone OpenType font with .notdef plus the glyphs for the
/// requested code points (and their composite dependencies). Chars absent from
/// the font are skipped; if none are present it errors.
pub fn subset_font(
    font_bytes: &[u8],
    chars: impl IntoIterator<Item = char>,
) -> Result<Vec<u8>, FontSubsetError> {
    let font_file = ReadScope::new(font_bytes)
        .read::<FontData>()
        .map_err(|e| FontSubsetError::Parse(e.to_string()))?;
    let provider = font_file
        .table_provider(0)
        .map_err(|e| FontSubsetError::Parse(e.to_string()))?;
    let mut font = Font::new(provider).map_err(|e| FontSubsetError::Parse(e.to_string()))?;

    let mut gids: Vec<u16> = vec![0]; // .notdef must be present
    for ch in chars {
        let gid = font
            .lookup_glyph_index(ch, MatchingPresentation::NotRequired, None)
            .0;
        if gid != 0 && !gids.contains(&gid) {
            gids.push(gid);
        }
    }
    if gids.len() == 1 {
        return Err(FontSubsetError::NoGlyphs);
    }
    gids.sort_unstable();

    let provider = font_file
        .table_provider(0)
        .map_err(|e| FontSubsetError::Parse(e.to_string()))?;
    // Minimal keeps a usable standalone font; Unicode cmap so renderers can map chars
    subset(
        &provider,
        &gids,
        &SubsetProfile::Minimal,
        CmapTarget::Unicode,
    )
    .map_err(|e| FontSubsetError::Subset(e.to_string()))
}

// spaces, line breaks and the zero-width and direction marks are laid out without a glyph
fn needs_glyph(character: char) -> bool {
    !(character.is_whitespace()
        || character.is_control()
        || matches!(
            character,
            '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2064}' | '\u{feff}'
        ))
}

pub fn characters_needing_glyphs(cues: &[StyledCue]) -> BTreeSet<char> {
    cues.iter()
        .filter(|cue| cue.image.is_none())
        .flat_map(|cue| cue.runs.iter().flat_map(|run| run.text.chars()))
        .filter(|&character| needs_glyph(character))
        .collect()
}

pub fn characters_missing_from_font(
    font_bytes: &[u8],
    characters: &BTreeSet<char>,
) -> Result<BTreeSet<char>, FontSubsetError> {
    let font_file = ReadScope::new(font_bytes)
        .read::<FontData>()
        .map_err(|e| FontSubsetError::Parse(e.to_string()))?;
    let provider = font_file
        .table_provider(0)
        .map_err(|e| FontSubsetError::Parse(e.to_string()))?;
    let mut font = Font::new(provider).map_err(|e| FontSubsetError::Parse(e.to_string()))?;
    Ok(characters
        .iter()
        .copied()
        .filter(|&character| {
            font.lookup_glyph_index(character, MatchingPresentation::NotRequired, None)
                .0
                == 0
        })
        .collect())
}

const MISSING_CHARACTERS_LISTED: usize = 8;

pub fn missing_glyphs_message(missing: &BTreeSet<char>, cues: &[StyledCue]) -> String {
    let listed: Vec<String> = missing
        .iter()
        .take(MISSING_CHARACTERS_LISTED)
        .map(|character| format!("{character} (U+{:04X})", u32::from(*character)))
        .collect();
    let more = missing.len().saturating_sub(MISSING_CHARACTERS_LISTED);
    let more = if more > 0 {
        format!(" and {more} more")
    } else {
        String::new()
    };
    let first_cue = cues
        .iter()
        .find(|cue| cue.image.is_none() && cue.plain_text().chars().any(|c| missing.contains(&c)))
        .map(|cue| {
            format!(
                ", first in the cue at {}",
                crate::hints::format_cue_time(cue.start_ms)
            )
        })
        .unwrap_or_default();
    format!("no glyph for {}{more}{first_cue}", listed.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use skrifa::{FontRef, MetadataProvider, Tag};
    use std::path::{Path, PathBuf};

    // some system .ttf files have CFF outlines or no latin cmap (CI runners hit
    // these); require glyf/loca and an 'A' mapping
    fn usable(p: &Path) -> bool {
        let Ok(bytes) = std::fs::read(p) else {
            return false;
        };
        let Ok(font) = FontRef::new(&bytes) else {
            return false;
        };
        font.table_data(Tag::new(b"loca")).is_some() && font.charmap().map('A').is_some()
    }

    /// Where each platform keeps the system fonts this test subsets.
    const SYSTEM_FONT_DIRECTORIES: &[&str] = if cfg!(target_os = "macos") {
        &["/System/Library/Fonts", "/Library/Fonts"]
    } else if cfg!(target_os = "windows") {
        &["C:\\Windows\\Fonts"]
    } else {
        &["/usr/share/fonts", "/usr/local/share/fonts"]
    };

    /// A system .ttf with glyf outlines and a latin cmap.
    fn system_ttf() -> PathBuf {
        find_ttf().unwrap_or_else(|| panic!("no usable .ttf under {SYSTEM_FONT_DIRECTORIES:?}"))
    }

    fn find_ttf() -> Option<PathBuf> {
        let mut stack: Vec<PathBuf> = SYSTEM_FONT_DIRECTORIES.iter().map(PathBuf::from).collect();
        while let Some(dir) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&dir) else {
                continue;
            };
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("ttf")) && usable(&p)
                {
                    return Some(p);
                }
            }
        }
        None
    }

    #[test]
    fn characters_the_font_lacks_are_named_with_the_cue_that_first_uses_them() {
        let bytes = std::fs::read(system_ttf()).unwrap();
        let cues = vec![
            StyledCue::text(
                1_000,
                2_000,
                vec![crate::subtitle_formats::StyledRun::plain("A b\u{200f}")],
            ),
            StyledCue::text(
                61_500,
                62_000,
                vec![crate::subtitle_formats::StyledRun::plain("A\u{10fffd}")],
            ),
        ];
        let needed = characters_needing_glyphs(&cues);
        assert_eq!(needed, BTreeSet::from(['A', 'b', '\u{10fffd}']));

        let missing = characters_missing_from_font(&bytes, &needed).unwrap();
        assert_eq!(missing, BTreeSet::from(['\u{10fffd}']));
        let message = missing_glyphs_message(&missing, &cues);
        assert!(
            message.contains("U+10FFFD") && message.contains("00:01:01.500"),
            "{message}"
        );
    }

    #[test]
    fn subset_keeps_requested_chars_and_shrinks() {
        let path = system_ttf();
        let bytes = std::fs::read(&path).unwrap();
        let chars = ['A', 'b', 'C', '1', ' '];
        let out = subset_font(&bytes, chars).unwrap();
        assert!(
            out.len() < bytes.len(),
            "subset {} not smaller than input {}",
            out.len(),
            bytes.len()
        );
        // independent check via skrifa: the subset still maps the requested chars
        let font = FontRef::new(&out).unwrap();
        let cmap = font.charmap();
        for ch in chars {
            assert!(cmap.map(ch).is_some(), "subset dropped char {ch:?}");
        }
    }

    #[test]
    fn subset_errors_when_no_chars_present() {
        let path = system_ttf();
        let bytes = std::fs::read(&path).unwrap();
        // a code point no Latin font will contain
        assert!(matches!(
            subset_font(&bytes, ['\u{10FFFD}']),
            Err(FontSubsetError::NoGlyphs)
        ));
    }
}
