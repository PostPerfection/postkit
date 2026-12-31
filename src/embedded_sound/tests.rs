use std::process::Command;

use super::*;

fn stream(index: usize, channels: u16, default: bool) -> AudioStream {
    AudioStream {
        index,
        channels,
        rear_pair_first: false,
        default,
    }
}

#[test]
fn several_mono_tracks_join_in_track_order() {
    let tracks: Vec<_> = (1..=6).map(|index| stream(index, 1, index == 1)).collect();
    assert_eq!(
        sound_of_streams(&tracks),
        Some(EmbeddedSound {
            stream_indexes: vec![1, 2, 3, 4, 5, 6],
            channels: 6,
            rear_pair_first: false,
        })
    );
}

#[test]
fn mixed_tracks_take_the_one_ffmpeg_takes() {
    let stereo_then_five_one = [stream(1, 2, false), stream(2, 6, false)];
    assert_eq!(
        sound_of_streams(&stereo_then_five_one)
            .unwrap()
            .stream_indexes,
        [2]
    );

    let default_stereo = [stream(1, 2, true), stream(2, 6, false)];
    assert_eq!(
        sound_of_streams(&default_stereo).unwrap().stream_indexes,
        [1]
    );

    let two_stereo = [stream(1, 2, false), stream(2, 2, false)];
    assert_eq!(sound_of_streams(&two_stereo).unwrap().stream_indexes, [1]);

    let one_mono = [stream(1, 1, true)];
    assert_eq!(sound_of_streams(&one_mono).unwrap().channels, 1);

    assert_eq!(sound_of_streams(&[]), None);
}

const TRACK_LEVELS: [f32; 3] = [0.1, 0.2, 0.3];

#[test]
fn a_video_with_mono_tracks_gives_one_sound_with_a_channel_per_track() {
    let dir = tempfile::tempdir().unwrap();
    let picture = dir.path().join("mono_tracks.mov");
    let mut make = Command::new("ffmpeg");
    make.args(["-v", "error", "-f", "lavfi", "-i"])
        .arg("testsrc2=size=64x48:rate=24:duration=1");
    for level in TRACK_LEVELS {
        make.args(["-f", "lavfi", "-i"])
            .arg(format!("aevalsrc={level}:sample_rate=48000:duration=1"));
    }
    for input in 0..=TRACK_LEVELS.len() {
        make.args(["-map", &input.to_string()]);
    }
    make.args(["-c:v", "libx264", "-c:a", "pcm_s24le"])
        .arg(&picture);
    assert!(
        make.status().unwrap().success(),
        "ffmpeg did not write the fixture"
    );

    assert_first_frame(&picture, &TRACK_LEVELS);
}

fn assert_first_frame(picture: &Path, levels: &[f32]) {
    let sound = embedded_sound(picture)
        .unwrap()
        .expect("the video carries sound");
    assert_eq!(sound.channels, levels.len() as u16);
    let dir = tempfile::tempdir().unwrap();
    let wav = dir.path().join("sound.wav");
    let extracted = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(picture)
        .args(sound.ffmpeg_arguments(&[]))
        .args(["-c:a", "pcm_s24le"])
        .arg(&wav)
        .status()
        .unwrap();
    assert!(extracted.success(), "ffmpeg did not take the sound");

    let mut reader = hound::WavReader::open(&wav).unwrap();
    assert_eq!(reader.spec().channels, levels.len() as u16);
    let full_scale = (1 << 23) as f32;
    let first_frame: Vec<f32> = reader
        .samples::<i32>()
        .take(levels.len())
        .map(|sample| sample.unwrap() as f32 / full_scale)
        .collect();
    for (channel, level) in levels.iter().enumerate() {
        assert!(
            (first_frame[channel] - level).abs() < 0.001,
            "channel {channel} is {} and not {level}",
            first_frame[channel]
        );
    }
}

fn eight_channel_video(picture: &Path, filter: &str) {
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-f", "lavfi", "-i"])
        .arg("testsrc2=size=64x48:rate=24:duration=1")
        .args(["-f", "lavfi", "-i"])
        .arg("aevalsrc=0.1|0.2|0.3|0.4|0.5|0.6|0.7|0.8:c=7.1:sample_rate=48000:duration=1")
        .args(["-af", filter])
        .args(["-c:v", "libx264", "-c:a", "pcm_s24le"])
        .arg(picture)
        .output()
        .unwrap();
    assert!(
        made.status.success(),
        "{}",
        String::from_utf8_lossy(&made.stderr)
    );
}

#[test]
fn a_declared_seven_one_track_gives_the_side_pair_before_the_rear_pair() {
    let dir = tempfile::tempdir().unwrap();
    let picture = dir.path().join("seven_one.mov");
    eight_channel_video(&picture, "anull");
    assert_first_frame(&picture, &[0.1, 0.2, 0.3, 0.4, 0.7, 0.8, 0.5, 0.6]);
}

#[test]
fn eight_channels_with_no_layout_keep_their_order() {
    let dir = tempfile::tempdir().unwrap();
    let picture = dir.path().join("eight_channels.mkv");
    eight_channel_video(
        &picture,
        "pan=8c|c0=c0|c1=c1|c2=c2|c3=c3|c4=c4|c5=c5|c6=c6|c7=c7",
    );
    assert_first_frame(&picture, &[0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8]);
}

#[test]
fn one_track_with_no_filters_maps_the_stream_itself() {
    let sound = EmbeddedSound {
        stream_indexes: vec![2],
        channels: 6,
        rear_pair_first: false,
    };
    assert_eq!(sound.ffmpeg_arguments(&[]), ["-map", "0:2"]);
    assert_eq!(
        sound.ffmpeg_arguments(&["volume=0.5"]),
        [
            "-filter_complex",
            "[0:2]volume=0.5[sound]",
            "-map",
            "[sound]"
        ]
    );
}

#[test]
fn one_mono_track_of_a_transport_stream_stays_mono() {
    let dir = tempfile::tempdir().unwrap();
    let picture = dir.path().join("mono.ts");
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-f", "lavfi", "-i"])
        .arg("testsrc2=size=64x48:rate=24:duration=1")
        .args(["-f", "lavfi", "-i"])
        .arg("sine=sample_rate=48000:duration=1")
        .args(["-c:v", "libx264", "-c:a", "mp2"])
        .arg(&picture)
        .output()
        .unwrap();
    assert!(
        made.status.success(),
        "{}",
        String::from_utf8_lossy(&made.stderr)
    );
    assert_eq!(
        embedded_sound(&picture).unwrap(),
        Some(EmbeddedSound {
            stream_indexes: vec![1],
            channels: 1,
            rear_pair_first: false,
        })
    );
}
