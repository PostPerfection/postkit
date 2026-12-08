const WHOLE_PERCENT: u64 = 100;

#[derive(Default)]
pub struct ProgressLines {
    last_printed: Option<(&'static str, Option<u64>)>,
}

impl ProgressLines {
    // the wizard GUIs parse these lines off a CLI's stderr, one per whole percent
    pub fn line_for(&mut self, stage: &'static str, done: u64, total: u64) -> Option<String> {
        // a zero total, such as a start report sent before the frames are counted, is no percent
        let percent = done.saturating_mul(WHOLE_PERCENT).checked_div(total);
        let printed = Some((stage, percent));
        if self.last_printed == printed {
            return None;
        }
        self.last_printed = printed;
        Some(format!("progress {stage} {done} {total}"))
    }

    pub fn print(&mut self, stage: &'static str, done: u64, total: u64) {
        if let Some(line) = self.line_for(stage, done, total) {
            eprintln!("{line}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HASHED_BYTES: u64 = 20_000_000_000;
    const READ_CHUNK_BYTES: u64 = 1 << 20;
    const MOST_LINES_PER_STAGE: usize = 101;

    #[test]
    fn a_long_stage_prints_one_line_per_whole_percent() {
        let mut progress_lines = ProgressLines::default();
        let mut lines: Vec<String> = progress_lines
            .line_for("hashes", 0, HASHED_BYTES)
            .into_iter()
            .collect();
        let mut done = 0;
        while done < HASHED_BYTES {
            done = (done + READ_CHUNK_BYTES).min(HASHED_BYTES);
            lines.extend(progress_lines.line_for("hashes", done, HASHED_BYTES));
        }

        assert_eq!(lines.len(), MOST_LINES_PER_STAGE);
        assert_eq!(lines[0], format!("progress hashes 0 {HASHED_BYTES}"));
        assert_eq!(
            lines.last().unwrap(),
            &format!("progress hashes {HASHED_BYTES} {HASHED_BYTES}")
        );
    }

    #[test]
    fn a_line_with_no_total_does_not_hide_the_last_line_of_the_stage() {
        let mut progress_lines = ProgressLines::default();
        let lines: Vec<String> = [(0, 0), (3, 3)]
            .into_iter()
            .filter_map(|(done, total)| progress_lines.line_for("encode", done, total))
            .collect();

        assert_eq!(lines, ["progress encode 0 0", "progress encode 3 3"]);
    }

    #[test]
    fn a_stage_that_starts_again_prints_its_lines_again() {
        let mut progress_lines = ProgressLines::default();
        let lines: Vec<String> = [0, 1, 0, 1]
            .into_iter()
            .filter_map(|done| progress_lines.line_for("frames", done, 1))
            .collect();

        assert_eq!(
            lines,
            [
                "progress frames 0 1",
                "progress frames 1 1",
                "progress frames 0 1",
                "progress frames 1 1"
            ]
        );
    }
}
