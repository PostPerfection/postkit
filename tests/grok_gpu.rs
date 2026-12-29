//! grok's accelerator plugin taking the encode and the decode, then handing
//! them back to the CPU.
//!
//! A reversible encode is lossless either way round, so the samples that come
//! back have to be the samples that went in whichever ran them. The frame
//! counter is what separates the two: it grows once per compress and once per
//! decompress the device handled, and it stands still after `use_cpu`.
//!
//! With the plugin on, the encode runs as one batch through the plugin's
//! pipeline, so the run is several frames long: every frame differs from every
//! other and each code stream has to decode back to its own frame.
//!
//! This test needs a machine with the plugin, which is what the `grok-gpu`
//! feature is for. A missing plugin fails it rather than skipping it.

#![cfg(any(feature = "grok-gpu", feature = "excalibur-gpu"))]

use postkit::grok_decoder;
use postkit::grok_encoder::{
    CompressParams, PhaseClocks, ProgressionOrder, RawFrame, accelerated_frames, gpu_active,
    initialize, use_cpu, use_gpu_from_environment,
};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

const WIDTH: u32 = 64;
const HEIGHT: u32 = 48;
const PRECISION: u8 = 12;
const MAX_SAMPLE: i32 = (1 << PRECISION) - 1;
const FRAME_COUNT: u64 = 12;
const TARGET_WIDTH: u32 = 2048;
const TARGET_HEIGHT: u32 = 1080;

// 230 Mbit/s at 24 fps, the shipped default, in bytes per frame
const TARGET_BYTES: u64 = 1_197_917;

// excalibur decodes a single frame on the CPU
const DEVICE_CALLS_PER_ROUND_TRIP: u64 = if cfg!(feature = "excalibur-gpu") {
    1
} else {
    2
};

// the fraction of the target the plugin's own allocator has to reach
const DEVICE_TARGET_FLOOR: f64 = 0.90;

/// A pattern where every component differs at every pixel and every frame
/// differs from its neighbours, so a swapped component, a row read at the wrong
/// offset or a code stream filed under the wrong frame cannot pass.
fn pattern(frame_index: u64) -> [Vec<i32>; 3] {
    let shift = frame_index as i32 * 137;
    let mut components = [Vec::new(), Vec::new(), Vec::new()];
    for y in 0..HEIGHT as i32 {
        for x in 0..WIDTH as i32 {
            components[0].push((x * 37 + y * 11 + shift) % (MAX_SAMPLE + 1));
            components[1].push((x * 5 + y * 71 + shift * 3) % (MAX_SAMPLE + 1));
            components[2].push((x * 13 + y * 29 + 7 + shift * 5) % (MAX_SAMPLE + 1));
        }
    }
    components
}

/// Encode `frames` pattern frames losslessly and hand back the directory the
/// code streams landed in.
fn encode_reversible_run(frames: u64) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let params = CompressParams {
        // reversible 5/3 wavelet at 1:1, so nothing is thrown away
        irreversible: false,
        compression_ratio: 1.0,
        mct: false,
        xyz_source_gamma: None,
        // a plain codestream: the cinema profiles constrain the raster
        profile: 0,
        num_resolutions: 3,
        progression: ProgressionOrder::Lrcp,
        ..CompressParams::default()
    };

    let mut next_index = 0u64;
    let result = postkit::grok_encoder::encode_pipeline(
        dir.path(),
        &params,
        frames,
        &Arc::new(AtomicBool::new(false)),
        &Arc::new(PhaseClocks::default()),
        |_| {
            if next_index >= frames {
                return None;
            }
            let frame = RawFrame::Planar {
                components: pattern(next_index),
                width: WIDTH,
                height: HEIGHT,
                precision: PRECISION,
                index: next_index,
            };
            next_index += 1;
            Some(frame)
        },
        |_| {},
    );
    assert!(result.success, "encode failed: {}", result.error);
    assert_eq!(result.frames_encoded, frames, "not every frame was written");
    dir
}

/// Encode a run and decode every frame back, asserting each code stream carries
/// its own frame's samples.
fn round_trip_returns_the_source_samples(label: &str) {
    let dir = encode_reversible_run(FRAME_COUNT);

    for index in 0..FRAME_COUNT {
        let path = dir.path().join(format!("frame_{index:08}.j2c"));
        let codestream = std::fs::read(&path)
            .unwrap_or_else(|e| panic!("{label}: frame {index} was not written: {e}"));
        assert!(!codestream.is_empty(), "{label}: frame {index} is empty");

        let frame = grok_decoder::decode(codestream, 0)
            .unwrap_or_else(|e| panic!("{label}: frame {index}: {e}"));
        assert_eq!((frame.width, frame.height), (WIDTH, HEIGHT), "{label}");
        assert_eq!(frame.precision, PRECISION, "{label}");
        assert_eq!(frame.components.len(), 3, "{label}");

        let sent = pattern(index);
        for (component, (got, want)) in frame.components.iter().zip(sent.iter()).enumerate() {
            assert_eq!(
                got.len(),
                want.len(),
                "{label}: frame {index} component {component} came back the wrong length"
            );
            let first_difference = got.iter().zip(want.iter()).position(|(a, b)| a != b);
            assert!(
                first_difference.is_none(),
                "{label}: frame {index} component {component} differs at sample {:?}: \
                 got {:?}, want {:?}",
                first_difference,
                first_difference.map(|i| got[i]),
                first_difference.map(|i| want[i]),
            );
        }
    }
}

// noise is incompressible enough to land a rate allocation on its ceiling
fn noise_2k_frame(index: u64) -> RawFrame {
    let mut state = 7u32.wrapping_add(index as u32).wrapping_mul(2654435761);
    let mut components = [Vec::new(), Vec::new(), Vec::new()];
    for component in components.iter_mut() {
        for _ in 0..(TARGET_WIDTH * TARGET_HEIGHT) {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            component.push(((state >> 8) as i32) & MAX_SAMPLE);
        }
    }
    RawFrame::Planar {
        components,
        width: TARGET_WIDTH,
        height: TARGET_HEIGHT,
        precision: PRECISION,
        index,
    }
}

fn a_device_encode_holds_the_byte_target() {
    const FRAMES: u64 = 4;
    let dir = tempfile::tempdir().unwrap();
    let params = CompressParams {
        target_codestream_bytes: Some(TARGET_BYTES),
        ..CompressParams::default()
    };

    let before = accelerated_frames();
    let mut next_index = 0u64;
    let result = postkit::grok_encoder::encode_pipeline(
        dir.path(),
        &params,
        FRAMES,
        &Arc::new(AtomicBool::new(false)),
        &Arc::new(PhaseClocks::default()),
        |_| {
            if next_index >= FRAMES {
                return None;
            }
            let frame = noise_2k_frame(next_index);
            next_index += 1;
            Some(frame)
        },
        |_| {},
    );
    assert!(result.success, "device encode failed: {}", result.error);
    assert_eq!(result.frames_encoded, FRAMES);
    assert!(
        accelerated_frames() > before,
        "the encode never reached the device, so it measures the cpu allocator"
    );

    for index in 0..FRAMES {
        let path = dir.path().join(format!("frame_{index:08}.j2c"));
        let size = std::fs::metadata(&path).unwrap().len();
        let reached = size as f64 / TARGET_BYTES as f64;
        assert!(
            size <= TARGET_BYTES,
            "frame {index} is {size} bytes, over the {TARGET_BYTES} byte target"
        );
        assert!(
            reached >= DEVICE_TARGET_FLOOR,
            "frame {index} is {size} bytes, only {reached} of the {TARGET_BYTES} byte target"
        );
    }
}

#[cfg(feature = "excalibur-gpu")]
mod batch_decode {
    use super::*;
    use postkit::device_decode::{DecodeBatch, FrameQueue, Xyz12lePicture};
    use std::sync::Mutex;
    use std::sync::mpsc::{Sender, channel};

    struct Codestream {
        index: usize,
        bytes: Vec<u8>,
    }

    impl AsRef<[u8]> for Codestream {
        fn as_ref(&self) -> &[u8] {
            &self.bytes
        }
    }

    struct Queue {
        waiting: Mutex<Vec<Codestream>>,
        drained: Mutex<Sender<()>>,
        pictures: Mutex<Sender<(usize, Option<Xyz12lePicture>)>>,
    }

    impl FrameQueue for Queue {
        type Frame = Codestream;

        fn next(&self) -> Option<Codestream> {
            let next = self.waiting.lock().unwrap().pop();
            if next.is_none() {
                let _ = self.drained.lock().unwrap().send(());
            }
            next
        }

        fn finished(&self, frame: Codestream, picture: Option<Xyz12lePicture>) {
            let pictures = self.pictures.lock().unwrap();
            pictures.send((frame.index, picture)).unwrap();
        }
    }

    pub fn returns_the_source_samples_and_hands_back_a_broken_frame() {
        let dir = encode_reversible_run(FRAME_COUNT);
        let mut codestreams: Vec<Codestream> = (0..FRAME_COUNT as usize)
            .map(|index| Codestream {
                index,
                bytes: std::fs::read(dir.path().join(format!("frame_{index:08}.j2c"))).unwrap(),
            })
            .collect();
        let shape = codestreams[0].bytes.clone();
        let broken = codestreams.len();
        codestreams.push(Codestream {
            index: broken,
            bytes: b"not a codestream".to_vec(),
        });

        let (drained_sender, drained) = channel();
        let (picture_sender, pictures) = channel();
        let before = accelerated_frames();
        let batch = DecodeBatch::begin(
            &shape,
            Queue {
                waiting: Mutex::new(codestreams),
                drained: Mutex::new(drained_sender),
                pictures: Mutex::new(picture_sender),
            },
        )
        .unwrap()
        .expect("the device decodes this shape");
        drained.recv().unwrap();
        batch.end().unwrap();
        assert_eq!(accelerated_frames(), before + FRAME_COUNT);

        let mut returned: Vec<_> = pictures.iter().collect();
        returned.sort_by_key(|(index, _)| *index);
        assert_eq!(returned.len(), broken + 1);
        let (_, refused) = returned.pop().unwrap();
        assert!(refused.is_none(), "a broken frame has to be handed back");
        for (index, picture) in returned {
            let picture = picture.unwrap_or_else(|| panic!("frame {index} was handed back"));
            assert_eq!((picture.width, picture.height), (WIDTH, HEIGHT));
            let source = grok_decoder::DecodedFrame {
                width: WIDTH,
                height: HEIGHT,
                precision: PRECISION,
                components: pattern(index as u64).to_vec(),
                chroma_subsampled: false,
            };
            assert!(
                picture.samples == source.to_xyz12le().unwrap(),
                "frame {index} differs from its source"
            );
        }
    }
}

/// One test, because the plugin is a switch for the whole process and two
/// tests would race over it.
#[test]
fn the_device_takes_every_call_after_use_gpu_and_none_after_use_cpu() {
    initialize(0);
    if let Err(reason) = use_gpu_from_environment() {
        panic!("{reason}");
    }
    assert!(gpu_active(), "use_gpu returned Ok without recording it");

    let before_device = accelerated_frames();
    round_trip_returns_the_source_samples("on the device");
    assert_eq!(
        accelerated_frames(),
        before_device + FRAME_COUNT * DEVICE_CALLS_PER_ROUND_TRIP,
        "the device has to have run every call it takes"
    );

    a_device_encode_holds_the_byte_target();
    #[cfg(feature = "excalibur-gpu")]
    batch_decode::returns_the_source_samples_and_hands_back_a_broken_frame();

    use_cpu();
    assert!(!gpu_active(), "use_cpu left the accelerator recorded as on");

    let before_cpu = accelerated_frames();
    round_trip_returns_the_source_samples("on the cpu");
    assert_eq!(
        accelerated_frames(),
        before_cpu,
        "use_cpu has to keep every frame off the device"
    );
}
