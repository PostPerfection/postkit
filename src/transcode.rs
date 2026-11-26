use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::io::{BufRead, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const CANCEL_POLL_INTERVAL: Duration = Duration::from_millis(50);
const CANCELLED_ERROR: &str = "cancelled before the transcode finished";
const MICROSECONDS_PER_SECOND: f64 = 1_000_000.0;
// ffmpeg writes key=value progress lines to the -progress target
const FFMPEG_PROGRESS_ARGS: [&str; 3] = ["-progress", "pipe:1", "-nostats"];
const FFMPEG_OUT_TIME_KEY: &str = "out_time_us=";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FfmpegProgress {
    pub done_microseconds: u64,
    pub total_microseconds: u64,
}

/// Transcode options (ffmpeg-based).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TranscodeOptions {
    pub input: PathBuf,
    pub output: PathBuf,
    pub codec: String,
    pub resolution: Option<(u32, u32)>,
    pub fps: Option<f64>,
    pub bitrate: Option<String>,
    pub audio_codec: Option<String>,
    pub extra_args: Vec<String>,
    #[serde(skip)]
    pub cancel: Arc<AtomicBool>,
}

/// Transcode result.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TranscodeResult {
    pub success: bool,
    pub error: String,
    pub output: PathBuf,
}

/// Transcode media via ffmpeg.
pub fn transcode(
    opts: &TranscodeOptions,
    on_progress: impl FnMut(FfmpegProgress),
) -> TranscodeResult {
    let mut args: Vec<OsString> = vec!["-y".into(), "-i".into(), opts.input.clone().into()];
    if !opts.codec.is_empty() {
        args.extend(["-c:v".into(), opts.codec.clone().into()]);
    }
    if let Some((w, h)) = opts.resolution {
        args.extend(["-s".into(), format!("{w}x{h}").into()]);
    }
    if let Some(fps) = opts.fps {
        args.extend(["-r".into(), fps.to_string().into()]);
    }
    if let Some(ref br) = opts.bitrate {
        args.extend(["-b:v".into(), br.into()]);
    }
    if let Some(ref ac) = opts.audio_codec {
        args.extend(["-c:a".into(), ac.into()]);
    }
    args.extend(opts.extra_args.iter().map(OsString::from));
    args.push(opts.output.clone().into());

    let (success, error) = match run_ffmpeg_until_cancelled(
        args,
        &opts.input,
        &opts.output,
        &opts.cancel,
        on_progress,
    ) {
        Ok(()) => (true, String::new()),
        Err(error) => (false, error),
    };
    TranscodeResult {
        success,
        error,
        output: opts.output.clone(),
    }
}

enum Ending {
    Exited(ExitStatus),
    Cancelled,
}

pub fn run_ffmpeg_until_cancelled(
    args: Vec<OsString>,
    input: &Path,
    output: &Path,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(FfmpegProgress),
) -> Result<(), String> {
    let seconds = crate::picture_processing::probe_duration_seconds(
        input,
        crate::encode::DecodeSource::Video,
    )
    .ok_or_else(|| format!("cannot read the running time of {}", input.display()))?;
    let total_microseconds = (seconds * MICROSECONDS_PER_SECOND) as u64;
    let mut child = Command::new("ffmpeg")
        .args(FFMPEG_PROGRESS_ARGS)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Failed to run ffmpeg: {e}"))?;
    // a full stderr pipe would stall ffmpeg before it exits
    let mut stderr = child.stderr.take().expect("stderr is piped");
    let stderr_reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stderr.read_to_end(&mut bytes);
        String::from_utf8_lossy(&bytes).into_owned()
    });
    let stdout = child.stdout.take().expect("stdout is piped");
    let (sender, receiver) = std::sync::mpsc::channel::<u64>();
    let progress_reader = std::thread::spawn(move || {
        for line in std::io::BufReader::new(stdout)
            .lines()
            .map_while(Result::ok)
        {
            // ffmpeg writes N/A before the first frame is out
            let Some(done) = line
                .strip_prefix(FFMPEG_OUT_TIME_KEY)
                .and_then(|value| value.parse::<u64>().ok())
            else {
                continue;
            };
            if sender.send(done).is_err() {
                return;
            }
        }
    });
    let mut report_progress = || {
        for done in receiver.try_iter() {
            on_progress(FfmpegProgress {
                // ffmpeg's out_time can pass the container duration by a frame
                done_microseconds: done.min(total_microseconds),
                total_microseconds,
            });
        }
    };
    let ending = wait_or_kill(&mut child, cancel, &mut report_progress);
    progress_reader
        .join()
        .expect("the progress reader does not panic");
    report_progress();
    let stderr = stderr_reader
        .join()
        .expect("the stderr reader does not panic");
    match ending? {
        Ending::Exited(status) if status.success() => {
            on_progress(FfmpegProgress {
                done_microseconds: total_microseconds,
                total_microseconds,
            });
            Ok(())
        }
        Ending::Exited(_) => Err(stderr),
        Ending::Cancelled => match std::fs::remove_file(output) {
            Ok(()) => Err(CANCELLED_ERROR.to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(CANCELLED_ERROR.to_string()),
            Err(e) => Err(format!(
                "{CANCELLED_ERROR}, and the partial {} could not be removed: {e}",
                output.display()
            )),
        },
    }
}

fn wait_or_kill(
    child: &mut Child,
    cancel: &AtomicBool,
    on_poll: &mut impl FnMut(),
) -> Result<Ending, String> {
    loop {
        on_poll();
        if let Some(status) = child
            .try_wait()
            .map_err(|e| format!("Failed to wait for ffmpeg: {e}"))?
        {
            return Ok(Ending::Exited(status));
        }
        if cancel.load(Ordering::Relaxed) {
            child
                .kill()
                .map_err(|e| format!("Failed to stop ffmpeg: {e}"))?;
            child
                .wait()
                .map_err(|e| format!("Failed to wait for ffmpeg: {e}"))?;
            return Ok(Ending::Cancelled);
        }
        std::thread::sleep(CANCEL_POLL_INTERVAL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE_SECONDS: &str = "2";

    fn test_video(directory: &Path) -> PathBuf {
        let source = directory.join("source.mkv");
        let made = Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x240:rate=24",
            ])
            .args(["-t", SOURCE_SECONDS])
            .arg(&source)
            .output()
            .unwrap();
        assert!(
            made.status.success(),
            "{}",
            String::from_utf8_lossy(&made.stderr)
        );
        source
    }

    #[test]
    fn a_cancelled_transcode_removes_its_partial_output() {
        let directory = tempfile::tempdir().unwrap();
        let source = test_video(directory.path());
        let output = directory.path().join("partial.mkv");
        std::fs::write(&output, b"partial").unwrap();
        let args = vec![
            "-y".into(),
            "-i".into(),
            source.clone().into(),
            output.clone().into(),
        ];
        let cancel = AtomicBool::new(true);

        let result = run_ffmpeg_until_cancelled(args, &source, &output, &cancel, |_| {});

        assert_eq!(result, Err(CANCELLED_ERROR.to_string()));
        assert!(!output.exists(), "the cancelled transcode left its output");
    }

    #[test]
    fn a_transcode_reports_running_time_up_to_the_whole_input() {
        let directory = tempfile::tempdir().unwrap();
        let source = test_video(directory.path());
        let opts = TranscodeOptions {
            input: source,
            output: directory.path().join("out.mkv"),
            codec: "ffv1".into(),
            ..Default::default()
        };
        let mut reports = Vec::new();

        let result = transcode(&opts, |progress| reports.push(progress));

        assert!(result.success, "{}", result.error);
        let total = reports
            .last()
            .expect("progress was reported")
            .total_microseconds;
        assert!((1_900_000..=2_100_000).contains(&total), "{total}");
        assert!(
            reports.is_sorted_by_key(|report| report.done_microseconds),
            "{reports:?}"
        );
        assert_eq!(
            reports.last().unwrap().done_microseconds,
            total,
            "{reports:?}"
        );
    }
}
