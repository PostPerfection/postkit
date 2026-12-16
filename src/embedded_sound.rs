use std::path::Path;

use crate::probe::{ffprobe_json, ffprobe_number};

const FFPROBE_DEFAULT_DISPOSITION: u8 = 1;

#[derive(Debug, PartialEq)]
pub struct EmbeddedSound {
    pub stream_indexes: Vec<usize>,
    pub channels: u16,
}

#[derive(Debug)]
struct AudioStream {
    index: usize,
    channels: u16,
    default: bool,
}

pub fn embedded_sound(picture: &Path) -> Result<Option<EmbeddedSound>, String> {
    let probed = ffprobe_json(
        picture,
        &[
            "-select_streams",
            "a",
            "-show_entries",
            "stream=index,channels:stream_disposition=default",
        ],
    )?;
    let streams = probed["streams"]
        .as_array()
        .into_iter()
        .flatten()
        .map(audio_stream)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(sound_of_streams(&streams))
}

fn audio_stream(stream: &serde_json::Value) -> Result<AudioStream, String> {
    let unreadable = || format!("ffprobe gave an audio stream {stream}");
    let default: u8 = ffprobe_number(&stream["disposition"], "default").ok_or_else(unreadable)?;
    Ok(AudioStream {
        index: ffprobe_number(stream, "index").ok_or_else(unreadable)?,
        channels: ffprobe_number(stream, "channels").ok_or_else(unreadable)?,
        default: default == FFPROBE_DEFAULT_DISPOSITION,
    })
}

fn sound_of_streams(streams: &[AudioStream]) -> Option<EmbeddedSound> {
    let all_mono = streams.iter().all(|stream| stream.channels == 1);
    if streams.len() > 1 && all_mono {
        return Some(EmbeddedSound {
            stream_indexes: streams.iter().map(|stream| stream.index).collect(),
            channels: streams.len() as u16,
        });
    }
    // ffmpeg with no map takes a default stream first, then the widest, then the first of equals
    let chosen = streams
        .iter()
        .rev()
        .max_by_key(|stream| (stream.default, stream.channels))?;
    Some(EmbeddedSound {
        stream_indexes: vec![chosen.index],
        channels: chosen.channels,
    })
}

impl EmbeddedSound {
    pub fn ffmpeg_arguments(&self, filters: &[&str]) -> Vec<String> {
        let count = self.stream_indexes.len();
        let join = (count > 1).then(|| format!("amerge=inputs={count}"));
        let chain: Vec<&str> = join
            .as_deref()
            .into_iter()
            .chain(filters.iter().copied())
            .collect();
        if chain.is_empty() {
            return vec!["-map".into(), format!("0:{}", self.stream_indexes[0])];
        }
        let inputs: String = self
            .stream_indexes
            .iter()
            .map(|index| format!("[0:{index}]"))
            .collect();
        vec![
            "-filter_complex".into(),
            format!("{inputs}{}[sound]", chain.join(",")),
            "-map".into(),
            "[sound]".into(),
        ]
    }
}

#[cfg(test)]
mod tests;
