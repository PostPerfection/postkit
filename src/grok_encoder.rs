//! In-process JPEG 2000 encoding via Grok FFI with a bounded work queue.
//!
//! Architecture (mirrors dcpomatic):
//!   [Producer] → bounded queue → [N encoder threads] → [Writer thread] → disk
//!
//! - Producer pushes raw XYZ frames into a bounded queue (backpressure when full)
//! - N encoder threads pop frames, compress via `grk_compress()` in-process
//! - Encoded data is sent to a writer channel for async disk I/O
//!
//! Enable with the `grok-ffi` cargo feature.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

#[cfg(feature = "excalibur")]
mod excalibur_codec;
#[cfg(feature = "excalibur")]
mod excalibur_gpu;
#[cfg(feature = "ffmpeg")]
mod video_pipeline;
#[cfg(feature = "excalibur")]
use excalibur_codec::compress_frame_once;
#[cfg(feature = "excalibur")]
pub use excalibur_codec::compress_yuv422_frame;
#[cfg(feature = "excalibur")]
pub(crate) use excalibur_gpu::active_device;
#[cfg(feature = "excalibur")]
use excalibur_gpu::{Batch, BatchInput, submit_frame_to_batch};
#[cfg(feature = "excalibur")]
pub use excalibur_gpu::{
    accelerated_frames, gpu_active, use_cpu, use_gpu, use_gpu_with_authentication,
};
#[cfg(feature = "ffmpeg")]
pub use video_pipeline::{
    encode_video_pipeline, encode_video_pipeline_resumable,
    encode_video_pipeline_resumable_with_mxf_feed,
};

/// Byte order of the 16-bit samples in a packed rgb48 frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleOrder {
    Big,
    Little,
}

/// A raw frame ready for JPEG 2000 compression.
/// Can be either planar (from TIFF loader) or packed interleaved (from the decode).
pub enum RawFrame {
    /// Planar component buffers: [R, G, B], each with width*height i32 values
    Planar {
        components: [Vec<i32>; 3],
        width: u32,
        height: u32,
        precision: u8,
        index: u64,
    },
    /// Packed interleaved rgb48 bytes, 6 bytes per pixel, in `order`. Only
    /// grok's accelerator plugin takes the little-endian layout, as one
    /// interleaved buffer: everything else deinterleaves the frame on the host.
    Packed {
        data: Vec<u8>,
        order: SampleOrder,
        width: u32,
        height: u32,
        precision: u8,
        index: u64,
    },
    /// The source's own planar YUV exactly as the decode copied it out:
    /// the whole luma plane, then blue chroma, then red chroma, laid out by
    /// [`crate::encode::PlanarYuvPixelFormat::plane_layout`]. Only grok's
    /// accelerator plugin takes these: it upsamples the chroma and converts the
    /// colour on the device.
    PlanarYuv {
        data: Vec<u8>,
        format: crate::encode::YuvFrameFormat,
        width: u32,
        height: u32,
        index: u64,
    },
}

/// The depth grok's plugin writes samples at when it converts a planar YUV
/// frame, whether it ends in X'Y'Z' or in RGB. It is the depth both the cinema
/// profiles and IMF App 2E carry, so nothing is shifted after it.
pub const PLANAR_YUV_SAMPLE_PRECISION: u8 = 12;

impl RawFrame {
    pub fn index(&self) -> u64 {
        match self {
            RawFrame::Planar { index, .. }
            | RawFrame::Packed { index, .. }
            | RawFrame::PlanarYuv { index, .. } => *index,
        }
    }

    pub fn width(&self) -> u32 {
        match self {
            RawFrame::Planar { width, .. }
            | RawFrame::Packed { width, .. }
            | RawFrame::PlanarYuv { width, .. } => *width,
        }
    }

    pub fn height(&self) -> u32 {
        match self {
            RawFrame::Planar { height, .. }
            | RawFrame::Packed { height, .. }
            | RawFrame::PlanarYuv { height, .. } => *height,
        }
    }

    /// The depth of the samples the compressor sees, which for a planar YUV
    /// frame is what the plugin's conversion writes rather than what the decode
    /// handed over.
    pub fn precision(&self) -> u8 {
        match self {
            RawFrame::Planar { precision, .. } | RawFrame::Packed { precision, .. } => *precision,
            RawFrame::PlanarYuv { .. } => PLANAR_YUV_SAMPLE_PRECISION,
        }
    }
}

/// Encoded J2K frame output.
pub struct EncodedFrame {
    pub data: Vec<u8>,
    pub index: u64,
}

/// Compression parameters for DCI JPEG 2000.
#[derive(Debug, Clone)]
pub struct CompressParams {
    /// Compression ratio (e.g. 10.0 for 10:1), ignored under `target_codestream_bytes`.
    pub compression_ratio: f64,
    pub target_codestream_bytes: Option<u64>,
    /// A PSNR target in dB that grok allocates layers by instead of the
    /// compression ratio. `codestream_byte_cap` still holds: grok is given it
    /// as `max_cs_size` and prefers it over the quality target.
    pub quality_psnr: Option<f64>,
    /// Per-codestream byte cap, the same one the writer checks, given to grok as `max_cs_size`.
    pub codestream_byte_cap: Option<u64>,
    /// Number of decomposition levels (default 6 for 2K)
    pub num_resolutions: u8,
    /// Codeblock size (DCI requires 32×32)
    pub codeblock_size: u32,
    /// Progression order: CPRL for DCI
    pub progression: ProgressionOrder,
    /// Number of quality layers
    pub num_layers: u16,
    /// RSIZ profile. A plain cinema profile (0x0003 or 0x0004) is written as
    /// 2K or 4K by each frame's raster, see [`crate::j2k::rsiz_for_raster`].
    pub profile: u16,
    /// Guard bits
    pub num_guard_bits: u8,
    /// The exact rate the frames are at, 24000/1001 and not 24, so a detection
    /// timestamp converts to the frame number the CPL will carry
    pub edit_rate: crate::encode::FrameRate,
    /// Enable irreversible (lossy) wavelet
    pub irreversible: bool,
    /// Enable MCT (multi-component transform)
    pub mct: bool,
    /// Gamma grok's own Rec.709 RGB → DCI X'Y'Z' transform linearises the
    /// source with, None to leave the transform off
    pub xyz_source_gamma: Option<f32>,
    /// What the encoder threads do to each frame before compressing it.
    pub source_preparation: SourcePreparation,
    /// Threads per codec instance (set internally by pipeline)
    pub threads_per_codec: u32,
    /// Encoder threads the pipeline runs, 0 for one per available CPU
    pub encode_threads: u32,
    pub detect_picture_findings: bool,
    pub first_output_frame: u64,
    pub cpu_only: bool,
}

/// Bits a sample carries in the packed rgb48 layout the burns read.
const BURN_SAMPLE_BITS: u8 = 16;

/// The work each decoded frame gets on the encoder threads before it reaches
/// the compressor.
///
/// Every step goes through [`SourcePreparation::apply`], which fixes their
/// order: subtitles are authored in display RGB, so the burns land before any
/// colour conversion, this struct's own or the compressor's later one, and the
/// watermark lands over the subtitles. There is no knob for another order.
#[derive(Debug, Clone, Default)]
pub struct SourcePreparation {
    /// Subtitles composited into the picture, in display RGB. The caller keeps
    /// it off for a source that is already X'Y'Z', where display-RGB text would
    /// land in the wrong space.
    pub subtitle_burn: Option<Arc<crate::subtitle_raster::SubtitleBurn>>,
    /// A visible mark composited over the subtitles, held for the whole
    /// picture. Drawn in the code values the frame carries, so a caller marking
    /// X'Y'Z' essence gets the mark colour in X'Y'Z'.
    pub watermark: Option<Arc<crate::subtitle_raster::SubtitleBurn>>,
    /// Colour transform postkit runs over each frame, for a source space the
    /// compressor's own transform does not model (P3, Rec.2020), or for a
    /// source that has to reach Rec.709 RGB rather than X'Y'Z'. Setting it
    /// together with `xyz_source_gamma` converts the frame twice and is
    /// refused. Needs a packed 16-bit frame.
    pub colour_transform: Option<Arc<crate::colour::FrameColourTransform>>,
}

impl SourcePreparation {
    pub fn is_empty(&self) -> bool {
        self.subtitle_burn.is_none() && self.watermark.is_none() && self.colour_transform.is_none()
    }

    /// The burns in the order they are composited: subtitles first, the
    /// watermark over them.
    fn burns(&self) -> impl Iterator<Item = &Arc<crate::subtitle_raster::SubtitleBurn>> {
        self.subtitle_burn.iter().chain(self.watermark.iter())
    }

    /// Burn the subtitles in, then the watermark, then convert the colour. A
    /// packed 16-bit rgb48 frame takes all three, in either byte order; planar
    /// components take the burns alone.
    fn apply(
        &self,
        frame: &mut RawFrame,
        first_output_frame: u64,
        compressor_transform: bool,
    ) -> Result<(), String> {
        if self.is_empty() {
            return Ok(());
        }
        if compressor_transform && self.colour_transform.is_some() {
            return Err(
                "the compressor's X'Y'Z' transform and a source transform are both set: \
                 the frame would be converted twice"
                    .to_string(),
            );
        }
        let index = first_output_frame + frame.index();
        match frame {
            RawFrame::Packed {
                data,
                order,
                width,
                height,
                precision: BURN_SAMPLE_BITS,
                ..
            } => {
                for burn in self.burns() {
                    burn.burn_rgb48(data, *width, *height, *order, index)
                        .map_err(|e| e.to_string())?;
                }
                if let Some(transform) = &self.colour_transform {
                    transform.frame_rgb48_inplace(data, *order);
                }
                Ok(())
            }
            RawFrame::Planar {
                components,
                width,
                height,
                precision,
                ..
            } => {
                if self.colour_transform.is_some() {
                    return Err(
                        "a source colour transform reads a packed 16-bit RGB frame, and this \
                         one is planar"
                            .to_string(),
                    );
                }
                self.burn_planar(components, *width, *height, *precision, index)
            }
            _ => Err(
                "a subtitle burn, a watermark or a source colour transform needs a packed \
                 16-bit RGB frame or planar components"
                    .to_string(),
            ),
        }
    }

    /// Burn onto planar components by packing them into the rgb48 layout the
    /// burns read, each sample in the high bits of its 16-bit word the way
    /// [`crate::grok_decoder::DecodedFrame::to_xyz12le`] writes one, then
    /// shifting the result back. Shifting is exact both ways, so a pixel the
    /// burns leave alone comes back unchanged.
    fn burn_planar(
        &self,
        components: &mut [Vec<i32>; 3],
        width: u32,
        height: u32,
        precision: u8,
        index: u64,
    ) -> Result<(), String> {
        if precision == 0 || precision > BURN_SAMPLE_BITS {
            return Err(format!(
                "a burn packs samples into {BURN_SAMPLE_BITS}-bit words, so it cannot take \
                 {precision}-bit ones"
            ));
        }
        let samples = (width as usize) * (height as usize);
        for (at, component) in components.iter().enumerate() {
            if component.len() != samples {
                return Err(format!(
                    "component {at} holds {} samples, not the {samples} a {width}x{height} \
                     frame is",
                    component.len()
                ));
            }
        }
        let shift = u32::from(BURN_SAMPLE_BITS - precision);
        let highest = (1i32 << u32::from(precision)) - 1;
        let mut packed = vec![0u8; samples * 6];
        for sample in 0..samples {
            for (at, component) in components.iter().enumerate() {
                let value = (component[sample].clamp(0, highest) as u16) << shift;
                let byte = sample * 6 + at * 2;
                packed[byte..byte + 2].copy_from_slice(&value.to_be_bytes());
            }
        }
        for burn in self.burns() {
            burn.burn_rgb48(&mut packed, width, height, SampleOrder::Big, index)
                .map_err(|e| e.to_string())?;
        }
        for sample in 0..samples {
            for (at, component) in components.iter_mut().enumerate() {
                let byte = sample * 6 + at * 2;
                let value = u16::from_be_bytes([packed[byte], packed[byte + 1]]);
                component[sample] = i32::from(value >> shift);
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy)]
pub enum ProgressionOrder {
    Lrcp,
    Rlcp,
    Rpcl,
    Pcrl,
    Cprl,
}

impl CompressParams {
    /// grok sizes the per-frame byte budget from a whole rate, and DCI has only
    /// 24 and 48, so a 23.976 stream is a 24 fps one to the compressor.
    #[cfg(feature = "grok-ffi")]
    fn grok_frame_rate(&self) -> u16 {
        self.edit_rate.as_f64().round() as u16
    }
}

const DEFAULT_COMPRESSION_RATIO: f64 = 10.0;
pub const LOSSLESS_COMPRESSION_RATIO: f64 = 1.0;

impl CompressParams {
    pub fn for_profile(rsiz: u16) -> Self {
        let reversible = crate::j2k::is_reversible_imf_rsiz(rsiz);
        Self {
            profile: rsiz,
            irreversible: !reversible,
            compression_ratio: if reversible {
                LOSSLESS_COMPRESSION_RATIO
            } else {
                DEFAULT_COMPRESSION_RATIO
            },
            ..Self::default()
        }
    }
}

impl Default for CompressParams {
    fn default() -> Self {
        Self {
            compression_ratio: DEFAULT_COMPRESSION_RATIO,
            target_codestream_bytes: None,
            quality_psnr: None,
            codestream_byte_cap: None,
            num_resolutions: 6,
            codeblock_size: 32,
            progression: ProgressionOrder::Cprl,
            num_layers: 1,
            profile: 0x0003, // GRK_PROFILE_CINEMA_2K
            num_guard_bits: 1,
            edit_rate: crate::encode::FrameRate::whole(24),
            irreversible: true,
            mct: true,
            xyz_source_gamma: None,
            source_preparation: SourcePreparation::default(),
            threads_per_codec: 1,
            encode_threads: 0,
            detect_picture_findings: false,
            first_output_frame: 0,
            cpu_only: false,
        }
    }
}

/// The stretches of work an encode splits into, timed apart so a slow encode
/// can be blamed on the right one.
#[derive(Debug, Clone, Copy)]
pub enum EncodePhase {
    /// Blocked reading the next decoded frame from ffmpeg.
    DecoderWait,
    /// Subtitle burn and source colour transform on the encoder threads.
    Preparation,
    /// The grok compression call.
    Jpeg2000,
    /// Writing the codestream to disk.
    CodestreamWrite,
}

const PHASE_COUNT: usize = 4;
const NANOS_PER_SECOND: f64 = 1_000_000_000.0;

/// Cumulative time spent in each phase, in nanoseconds.
///
/// Preparation and JPEG 2000 run on every encoder thread at once and are summed
/// over them, so they can add up to more than the wall clock.
#[derive(Debug, Default)]
pub struct PhaseClocks {
    nanos: [AtomicU64; PHASE_COUNT],
}

impl PhaseClocks {
    pub fn add(&self, phase: EncodePhase, elapsed: std::time::Duration) {
        self.nanos[phase as usize].fetch_add(elapsed.as_nanos() as u64, Ordering::Relaxed);
    }

    pub fn seconds(&self, phase: EncodePhase) -> f64 {
        self.nanos[phase as usize].load(Ordering::Relaxed) as f64 / NANOS_PER_SECOND
    }
}

/// Progress information from the encoder pipeline.
#[derive(Debug, Clone)]
pub struct EncodeProgress {
    pub frames_encoded: u64,
    pub total_frames: u64,
    pub fps: f64,
    pub elapsed_secs: f64,
    /// Time blocked on the decoder.
    pub decode_wait_secs: f64,
    /// Time burning subtitles and converting colour, summed over the encoder
    /// threads, so it can exceed `elapsed_secs`.
    pub prepare_secs: f64,
    /// Time inside grok, summed over the encoder threads, so it can exceed
    /// `elapsed_secs`.
    pub encode_secs: f64,
    /// Time writing codestreams to disk.
    pub write_secs: f64,
}

impl EncodeProgress {
    fn new(
        frames_encoded: u64,
        total_frames: u64,
        elapsed_secs: f64,
        phase_clocks: &PhaseClocks,
    ) -> Self {
        Self {
            frames_encoded,
            total_frames,
            fps: if elapsed_secs > 0.0 {
                frames_encoded as f64 / elapsed_secs
            } else {
                0.0
            },
            elapsed_secs,
            decode_wait_secs: phase_clocks.seconds(EncodePhase::DecoderWait),
            prepare_secs: phase_clocks.seconds(EncodePhase::Preparation),
            encode_secs: phase_clocks.seconds(EncodePhase::Jpeg2000),
            write_secs: phase_clocks.seconds(EncodePhase::CodestreamWrite),
        }
    }
}

/// Result from the encoding pipeline.
#[derive(Debug, Clone)]
pub struct PipelineResult {
    pub success: bool,
    pub error: String,
    pub frames_encoded: u64,
    pub output_dir: PathBuf,
    /// Black and frozen runs blackdetect and freezedetect saw during the
    /// decode. Only a pipeline that runs ffmpeg itself fills this in: one fed
    /// frames by its caller reports nothing, because the caller's own decode is
    /// where the filters run.
    pub picture_findings: crate::picture_findings::PictureFindings,
}

/// Bounded work queue with condition-variable backpressure (mirrors dcpomatic's design).
///
/// FIFO. A full queue refilled as fast as it is drained would never hand out its
/// oldest item under LIFO, and the overlapped wrap holds every later frame while
/// it waits for that one.
pub struct BoundedQueue<T> {
    items: Mutex<std::collections::VecDeque<T>>,
    not_full: Condvar,
    not_empty: Condvar,
    capacity: usize,
    closed: AtomicBool,
}

impl<T> BoundedQueue<T> {
    pub fn new(capacity: usize) -> Self {
        Self {
            items: Mutex::new(std::collections::VecDeque::with_capacity(capacity)),
            not_full: Condvar::new(),
            not_empty: Condvar::new(),
            capacity,
            closed: AtomicBool::new(false),
        }
    }

    pub fn push(&self, item: T) -> bool {
        let mut queue = self.items.lock().unwrap();
        while queue.len() >= self.capacity {
            if self.closed.load(Ordering::Relaxed) {
                return false;
            }
            queue = self.not_full.wait(queue).unwrap();
        }
        if self.closed.load(Ordering::Relaxed) {
            return false;
        }
        queue.push_back(item);
        self.not_empty.notify_one();
        true
    }

    pub fn pop(&self) -> Option<T> {
        let mut queue = self.items.lock().unwrap();
        loop {
            if let Some(item) = queue.pop_front() {
                self.not_full.notify_one();
                return Some(item);
            }
            if self.closed.load(Ordering::Relaxed) {
                return None;
            }
            queue = self.not_empty.wait(queue).unwrap();
        }
    }

    pub fn close(&self) {
        // without the lock a pop between its closed check and its wait misses this notify
        let _queue = self.items.lock().unwrap();
        self.closed.store(true, Ordering::Relaxed);
        self.not_full.notify_all();
        self.not_empty.notify_all();
    }
}

pub struct FrameBufferPool {
    spare: Mutex<Vec<Vec<u8>>>,
}

impl FrameBufferPool {
    fn new() -> Self {
        Self {
            spare: Mutex::new(Vec::new()),
        }
    }

    pub fn take(&self, len: usize) -> Vec<u8> {
        let spare = self.spare.lock().unwrap().pop();
        match spare {
            Some(mut buffer) => {
                buffer.resize(len, 0);
                buffer
            }
            None => vec![0u8; len],
        }
    }

    fn recycle(&self, frame: RawFrame) {
        let buffer = match frame {
            RawFrame::Packed { data, .. } | RawFrame::PlanarYuv { data, .. } => data,
            RawFrame::Planar { .. } => return,
        };
        self.spare.lock().unwrap().push(buffer);
    }
}

pub const AUTOMATIC_ENCODE_THREADS: u32 = 0;

pub fn encode_thread_count(encode_threads: u32) -> usize {
    if encode_threads != AUTOMATIC_ENCODE_THREADS {
        return encode_threads as usize;
    }
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
}

/// Encode a sequence of raw XYZ frames using the in-process Grok FFI pipeline.
///
/// This is the high-performance path: N encoder threads share a bounded queue,
/// each calling `grk_compress()` directly (no subprocess overhead). Encoded
/// frames are written to disk by a dedicated writer thread.
///
/// `frame_producer` is called repeatedly to produce frames, with the pool its
/// buffers come back through. Return `None` when done.
///
/// `phase_clocks` collects the preparation, compression and write time; the
/// producer is the only one that can time its own wait on the decoder, so it
/// adds [`EncodePhase::DecoderWait`] itself.
pub fn encode_pipeline<F, P>(
    output_dir: &Path,
    params: &CompressParams,
    total_frames: u64,
    cancel: &Arc<AtomicBool>,
    phase_clocks: &Arc<PhaseClocks>,
    frame_producer: F,
    on_progress: P,
) -> PipelineResult
where
    F: FnMut(&FrameBufferPool) -> Option<RawFrame>,
    P: FnMut(EncodeProgress),
{
    encode_pipeline_with_mxf_feed(
        output_dir,
        params,
        total_frames,
        cancel,
        phase_clocks,
        None,
        None,
        frame_producer,
        on_progress,
    )
}

/// Like [`encode_pipeline`], but the writer thread also hands each codestream to
/// `mxf_feed` once it is on disk, so an MXF picture wrap can be written while the
/// encode runs instead of re-reading the whole J2K directory afterwards.
///
/// Frames reach the feed in the order they finish encoding, not in index order;
/// the wrap end reorders them. A feed that has stopped fails the encode, which is
/// how a wrap error gets out.
///
/// `codestream_byte_cap`, or the byte target when there is no cap, is checked
/// against each codestream as the writer puts it on disk, and the first frame
/// over it fails the run there rather than after the whole sequence has been
/// encoded. A PSNR target is held to the cap alone.
#[allow(clippy::too_many_arguments)]
pub fn encode_pipeline_with_mxf_feed<F, P>(
    output_dir: &Path,
    params: &CompressParams,
    total_frames: u64,
    cancel: &Arc<AtomicBool>,
    phase_clocks: &Arc<PhaseClocks>,
    mxf_feed: Option<crate::mxf_wrap::J2kFrameSender>,
    codestream_byte_cap: Option<u64>,
    mut frame_producer: F,
    mut on_progress: P,
) -> PipelineResult
where
    F: FnMut(&FrameBufferPool) -> Option<RawFrame>,
    P: FnMut(EncodeProgress),
{
    if let Err(e) = std::fs::create_dir_all(output_dir) {
        return PipelineResult {
            success: false,
            error: format!("Failed to create output directory: {e}"),
            frames_encoded: 0,
            output_dir: output_dir.to_path_buf(),
            picture_findings: crate::picture_findings::PictureFindings::default(),
        };
    }

    let num_threads = encode_thread_count(params.encode_threads);

    // grok >= 20.3.8 honors cparams.num_threads == 1 by giving each codec its
    // own inline executor, so n encoder threads => n independent single-thread
    // codecs with no global pool contention.
    let threads_per_codec = 1;
    let num_encoder_threads = num_threads;

    // Queue sized to keep all encoder threads fed without excessive memory use
    // (each 2K frame ≈ 21MB in planar i32)
    let queue_capacity = (num_encoder_threads * 2).clamp(4, 32);
    let input_queue: Arc<BoundedQueue<RawFrame>> = Arc::new(BoundedQueue::new(queue_capacity));
    let buffer_pool = Arc::new(FrameBufferPool::new());

    // Writer channel, bounded like the input queue: a disk that cannot keep up
    // blocks whoever is sending, the encoder threads or the plugin's callback
    // threads, instead of piling finished codestreams up in memory
    let (writer_tx, writer_rx) = std::sync::mpsc::sync_channel::<EncodedFrame>(queue_capacity);

    let frames_encoded = Arc::new(AtomicU64::new(0));
    let error_flag = Arc::new(AtomicBool::new(false));
    let first_error = Arc::new(Mutex::new(String::new()));

    let encode_start = std::time::Instant::now();

    // grok is asked to hold the target in rate mode, so a codestream over it is a defect
    let byte_limit = match (
        codestream_byte_cap,
        params.target_codestream_bytes,
        params.quality_psnr,
    ) {
        (cap, _, Some(_)) => cap,
        (Some(cap), Some(target), None) => Some(cap.min(target)),
        (cap, target, None) => cap.or(target),
    };

    // Writer thread — decoupled disk I/O
    let writer_output_dir = output_dir.to_path_buf();
    let writer_encoded_count = frames_encoded.clone();
    let writer_error_flag = error_flag.clone();
    let writer_first_error = first_error.clone();
    let writer_phase_clocks = phase_clocks.clone();
    let writer_input_queue = input_queue.clone();
    let first_output_frame = params.first_output_frame;
    let writer_handle = std::thread::spawn(move || {
        for frame in writer_rx {
            let path = writer_output_dir
                .join(format!("frame_{:08}.j2c", first_output_frame + frame.index));
            let write_start = std::time::Instant::now();
            let written = std::fs::write(&path, &frame.data);
            writer_phase_clocks.add(EncodePhase::CodestreamWrite, write_start.elapsed());
            if let Err(e) = written {
                fail_pipeline(
                    &writer_error_flag,
                    &writer_first_error,
                    &writer_input_queue,
                    format!("Write error frame {}: {e}", frame.index),
                );
                break;
            }
            if let Some(cap) = byte_limit
                && let Err(e) = crate::encode::check_codestream_size(&path, cap)
            {
                fail_pipeline(
                    &writer_error_flag,
                    &writer_first_error,
                    &writer_input_queue,
                    e,
                );
                break;
            }
            writer_encoded_count.fetch_add(1, Ordering::Relaxed);
            if let Some(feed) = &mxf_feed
                && let Err(e) = feed.send(frame.index, frame.data)
            {
                fail_pipeline(
                    &writer_error_flag,
                    &writer_first_error,
                    &writer_input_queue,
                    e,
                );
                break;
            }
        }
    });

    // Encoder threads
    let mut params = params.clone();
    params.threads_per_codec = threads_per_codec as u32;

    // The plugin's batch is fixed to one frame shape and needs it before the
    // first submit, so the first frame is pulled here and pushed ahead of the
    // rest. A PSNR target re-encodes by ratio when it overshoots the byte cap,
    // which the batch has no way to do, so it stays on the CPU.
    let mut pending_first_frame = None;
    let mut batch = None;
    if plugin_enabled_for(&params)
        && params.quality_psnr.is_none()
        && let Some(frame) = frame_producer(&buffer_pool)
    {
        match Batch::begin(
            &frame,
            &params,
            &writer_tx,
            &error_flag,
            &first_error,
            &input_queue,
        ) {
            Ok(started) => batch = started,
            // Native YUV needs the plugin's colour conversion.
            Err(e) if !matches!(frame, RawFrame::PlanarYuv { .. }) => {
                tracing::warn!("{e}; encoding this run on the CPU");
                params.cpu_only = true;
            }
            Err(e) => {
                drop(writer_tx);
                let _ = writer_handle.join();
                return PipelineResult {
                    success: false,
                    error: e,
                    frames_encoded: 0,
                    output_dir: output_dir.to_path_buf(),
                    picture_findings: crate::picture_findings::PictureFindings::default(),
                };
            }
        }
        pending_first_frame = Some(frame);
    }
    let batch_input = batch.as_ref().map(Batch::input);

    // every encoder thread narrows its rate search from whichever frame finished last
    let slope_hint = AtomicU16::new(0);
    let latest_raised = LatestRaisedCodestream::default();

    let frames_produced = std::thread::scope(|s| {
        let encoder_handles: Vec<_> = (0..num_encoder_threads)
            .map(|_| {
                let input_queue = input_queue.clone();
                let writer_tx = writer_tx.clone();
                let error_flag = error_flag.clone();
                let first_error = first_error.clone();
                let cancel = cancel.clone();
                let params = params.clone();
                let phase_clocks = phase_clocks.clone();
                let buffer_pool = buffer_pool.clone();
                let slope_hint = &slope_hint;
                let latest_raised = &latest_raised;

                s.spawn(move || {
                    encoder_thread_fn(
                        &input_queue,
                        &buffer_pool,
                        &writer_tx,
                        &error_flag,
                        &first_error,
                        &cancel,
                        &params,
                        &phase_clocks,
                        batch_input,
                        slope_hint,
                        latest_raised,
                    );
                })
            })
            .collect();

        // Drop our copy so writer sees hangup when all encoder threads finish
        drop(writer_tx);

        // Producer loop — feed frames into the bounded queue. Queue
        // backpressure paces this loop at encode speed, so it reports progress
        // too: the wait loop below only covers the final queue drain.
        let mut last_progress = std::time::Instant::now();
        let mut frames_produced = 0u64;
        loop {
            if cancel.load(Ordering::Relaxed) || error_flag.load(Ordering::Relaxed) {
                break;
            }

            match pending_first_frame
                .take()
                .or_else(|| frame_producer(&buffer_pool))
            {
                Some(frame) => {
                    if !input_queue.push(frame) {
                        break;
                    }
                    frames_produced += 1;
                }
                None => break,
            }

            if last_progress.elapsed().as_millis() >= 200 {
                last_progress = std::time::Instant::now();
                let done = frames_encoded.load(Ordering::Relaxed);
                let elapsed = encode_start.elapsed().as_secs_f64();
                on_progress(EncodeProgress::new(
                    done,
                    total_frames,
                    elapsed,
                    phase_clocks,
                ));
            }
        }

        // Signal encoder threads that no more frames are coming
        input_queue.close();

        // Scoped threads join here
        drop(encoder_handles);
        frames_produced
    });

    // The tail of the batch only reaches the callback in end(), so the drain
    // loop below has to wait for it.
    if let Some(batch) = batch
        && let Err(e) = batch.end()
    {
        fail_pipeline(&error_flag, &first_error, &input_queue, e);
    }

    // the producer may stop short of `total_frames`
    loop {
        let done = frames_encoded.load(Ordering::Relaxed);
        let elapsed = encode_start.elapsed().as_secs_f64();
        on_progress(EncodeProgress::new(
            done,
            total_frames,
            elapsed,
            phase_clocks,
        ));

        if done >= frames_produced
            || error_flag.load(Ordering::Relaxed)
            || cancel.load(Ordering::Relaxed)
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }

    // Wait for writer to flush
    let _ = writer_handle.join();

    if cancel.load(Ordering::Relaxed) {
        return PipelineResult {
            success: false,
            error: "Cancelled".to_string(),
            frames_encoded: frames_encoded.load(Ordering::Relaxed),
            output_dir: output_dir.to_path_buf(),
            picture_findings: crate::picture_findings::PictureFindings::default(),
        };
    }

    let err = first_error.lock().unwrap();
    if !err.is_empty() {
        return PipelineResult {
            success: false,
            error: err.clone(),
            frames_encoded: frames_encoded.load(Ordering::Relaxed),
            output_dir: output_dir.to_path_buf(),
            picture_findings: crate::picture_findings::PictureFindings::default(),
        };
    }

    PipelineResult {
        success: true,
        error: String::new(),
        frames_encoded: frames_encoded.load(Ordering::Relaxed),
        output_dir: output_dir.to_path_buf(),
        picture_findings: crate::picture_findings::PictureFindings::default(),
    }
}

/// Keep the first error and stop the rest of the pipeline. Closing the input
/// queue is what releases a producer already blocked pushing into a full queue,
/// which nothing drains once the encoder threads have gone.
fn fail_pipeline(
    error_flag: &AtomicBool,
    first_error: &Mutex<String>,
    input_queue: &BoundedQueue<RawFrame>,
    message: String,
) {
    error_flag.store(true, Ordering::Relaxed);
    let mut err = first_error.lock().unwrap();
    if err.is_empty() {
        *err = message;
    }
    input_queue.close();
}

/// Per-thread encoder function. Pops frames from the queue, compresses them
/// in-process via Grok FFI, and sends encoded data to the writer channel.
///
/// With `batch_input` set the thread submits each frame to the accelerator
/// plugin's running batch instead, and the batch's callback is what sends the
/// codestream to the writer channel.
#[allow(clippy::too_many_arguments)]
fn encoder_thread_fn(
    input_queue: &BoundedQueue<RawFrame>,
    buffer_pool: &FrameBufferPool,
    writer_tx: &std::sync::mpsc::SyncSender<EncodedFrame>,
    error_flag: &AtomicBool,
    first_error: &Mutex<String>,
    cancel: &AtomicBool,
    params: &CompressParams,
    phase_clocks: &PhaseClocks,
    batch_input: Option<&BatchInput>,
    slope_hint: &AtomicU16,
    latest_raised: &LatestRaisedCodestream,
) {
    // Pre-allocate output buffer once per thread and reuse across frames
    let buf_size = 2048 * 1080 * 3 * 2; // max 2K frame uncompressed size
    let mut output_buf = match batch_input {
        Some(_) => Vec::new(),
        None => vec![0u8; buf_size],
    };

    while !cancel.load(Ordering::Relaxed) && !error_flag.load(Ordering::Relaxed) {
        let Some(mut frame) = input_queue.pop() else {
            break;
        };

        let prepare_start = std::time::Instant::now();
        let prepared = params.source_preparation.apply(
            &mut frame,
            params.first_output_frame,
            params.xyz_source_gamma.is_some(),
        );
        phase_clocks.add(EncodePhase::Preparation, prepare_start.elapsed());

        if let Err(e) = prepared {
            fail_pipeline(
                error_flag,
                first_error,
                input_queue,
                format!("Encode failed frame {}: {e}", frame.index()),
            );
            break;
        }

        let encode_start = std::time::Instant::now();
        let compressed = match batch_input {
            Some(input) => submit_frame_to_batch(&frame, input).map(|()| None),
            None => compress_frame_grok(&frame, params, slope_hint, latest_raised, &mut output_buf)
                .map(Some),
        };
        phase_clocks.add(EncodePhase::Jpeg2000, encode_start.elapsed());

        let index = frame.index();
        buffer_pool.recycle(frame);
        match compressed {
            Ok(Some(data)) => {
                let encoded = EncodedFrame { data, index };
                if writer_tx.send(encoded).is_err() {
                    break;
                }
            }
            Ok(None) => {}
            Err(e) => {
                fail_pipeline(
                    error_flag,
                    first_error,
                    input_queue,
                    format!("Encode failed frame {index}: {e}"),
                );
                break;
            }
        }
    }
    // a producer blocked on the full queue only wakes when the queue closes
    if cancel.load(Ordering::Relaxed) {
        input_queue.close();
    }
}

// ─── Grok FFI compression ──────────────────────────────────────────────────

/// How grok sizes one codestream.
#[cfg(feature = "jpeg2000")]
pub(crate) enum Allocation {
    /// grok's rate/distortion curve at this ratio, with a non-zero `max_bytes` a hard ceiling.
    Ratio { ratio: f64, max_bytes: u64 },
    /// grok's layer allocation at this PSNR target. `max_cs_size` does nothing
    /// here, so the target alone decides the size.
    Quality { psnr: f64 },
}

/// The bit depth the cinema profiles' picture is written at.
#[cfg(feature = "jpeg2000")]
const CINEMA_SAMPLE_PRECISION: u8 = 12;

#[cfg(feature = "jpeg2000")]
const GROK_IMAGE_COMPONENTS: u64 = 3;

#[cfg(feature = "jpeg2000")]
const BITS_PER_BYTE: u64 = 8;

/// The cinema profiles encode 3 components at 12 bits, and grok measures its
/// compression ratio against that rather than against the samples it was given.
#[cfg(feature = "jpeg2000")]
fn cinema_raw_frame_bytes(width: u32, height: u32) -> u64 {
    width as u64 * height as u64 * GROK_IMAGE_COMPONENTS * CINEMA_SAMPLE_PRECISION as u64
        / BITS_PER_BYTE
}

// grok budgets numcomps * prec * pixels / (ratio * 8), so a byte target becomes that ratio
#[cfg(feature = "jpeg2000")]
fn rate_allocation(frame: &RawFrame, params: &CompressParams) -> Result<Allocation, String> {
    let cap = params.codestream_byte_cap;
    let Some(target) = params.target_codestream_bytes else {
        return Ok(Allocation::Ratio {
            ratio: params.compression_ratio,
            max_bytes: cap.unwrap_or(0),
        });
    };
    let (rsiz, image_precision, _) = frame_encoding_shape(frame, params)?;
    let precision = grok_image_precision(rsiz, image_precision);
    let image_bits =
        GROK_IMAGE_COMPONENTS * precision as u64 * frame.width() as u64 * frame.height() as u64;
    Ok(Allocation::Ratio {
        ratio: image_bits as f64 / (BITS_PER_BYTE * target.max(1)) as f64,
        max_bytes: cap.map_or(target, |cap| cap.min(target)),
    })
}

/// Compress a single frame using Grok's in-process C API via FFI.
///
/// Safety: requires `grk_initialize()` to have been called once globally.
/// Each call creates a codec, compresses to a memory buffer, and cleans up.
/// The `output_buf` is a reusable scratch buffer to avoid per-frame allocation.
#[cfg(feature = "jpeg2000")]
fn compress_frame_grok(
    frame: &RawFrame,
    params: &CompressParams,
    slope_hint: &AtomicU16,
    latest_raised: &LatestRaisedCodestream,
    output_buf: &mut Vec<u8>,
) -> Result<Vec<u8>, String> {
    let codestream = compress_frame_at_any_size(frame, params, slope_hint, output_buf)?;
    raise_to_minimum_cinema_size(codestream, params, latest_raised)
}

#[cfg(feature = "jpeg2000")]
fn compress_frame_at_any_size(
    frame: &RawFrame,
    params: &CompressParams,
    slope_hint: &AtomicU16,
    output_buf: &mut Vec<u8>,
) -> Result<Vec<u8>, String> {
    let Some(psnr) = params.quality_psnr else {
        let by_rate = rate_allocation(frame, params)?;
        return compress_frame_once(frame, params, by_rate, slope_hint, output_buf);
    };

    let compressed = compress_frame_once(
        frame,
        params,
        Allocation::Quality { psnr },
        slope_hint,
        output_buf,
    )?;
    let Some(cap) = params.codestream_byte_cap else {
        return Ok(compressed);
    };
    if compressed.len() as u64 <= cap {
        return Ok(compressed);
    }
    // grok holds to max_cs_size by rate but ignores it by quality, so a frame
    // the quality target cannot fit is compressed again by rate
    let by_ratio = Allocation::Ratio {
        ratio: cinema_raw_frame_bytes(frame.width(), frame.height()) as f64 / cap as f64,
        max_bytes: cap,
    };
    compress_frame_once(frame, params, by_ratio, slope_hint, output_buf)
}

// a Dolby DSS200 crashes on a cinema frame smaller than this
#[cfg(feature = "jpeg2000")]
const MINIMUM_CINEMA_CODESTREAM_BYTES: usize = 16384;

// every frame of a black run compresses to the same codestream
type LatestRaisedCodestream = Mutex<Option<(Vec<u8>, Arc<OnceLock<Result<Vec<u8>, String>>>)>>;

#[cfg(feature = "jpeg2000")]
const SMALLEST_NOISE_RANGE: u32 = 2;
#[cfg(feature = "jpeg2000")]
const NOISE_RANGE_LIMIT: u32 = 16;

#[cfg(feature = "jpeg2000")]
const NOISE_SEED: u32 = 42;
#[cfg(feature = "jpeg2000")]
const NOISE_MULTIPLIER: u32 = 1_664_525;
#[cfg(feature = "jpeg2000")]
const NOISE_INCREMENT: u32 = 1_013_904_223;
// the low bits of this generator repeat every few samples
#[cfg(feature = "jpeg2000")]
const NOISE_LOW_BITS_DROPPED: u32 = 16;

#[cfg(feature = "jpeg2000")]
fn rate_budget_bytes(width: u32, height: u32, params: &CompressParams) -> u64 {
    let by_rate = params.target_codestream_bytes.unwrap_or(
        (cinema_raw_frame_bytes(width, height) as f64 / params.compression_ratio) as u64,
    );
    params
        .codestream_byte_cap
        .map_or(by_rate, |cap| cap.min(by_rate))
}

#[cfg(feature = "jpeg2000")]
fn add_noise(components: &mut [Vec<i32>; 3], range: u32, highest: i32) {
    let mut state = NOISE_SEED;
    for component in components {
        for sample in component.iter_mut() {
            state = state
                .wrapping_mul(NOISE_MULTIPLIER)
                .wrapping_add(NOISE_INCREMENT);
            let noise = ((state >> NOISE_LOW_BITS_DROPPED) % range) as i32;
            let room_above = *sample + noise <= highest;
            *sample += if room_above { noise } else { -noise };
        }
    }
}

#[cfg(feature = "jpeg2000")]
fn raise_to_minimum_cinema_size(
    codestream: Vec<u8>,
    params: &CompressParams,
    latest_raised: &LatestRaisedCodestream,
) -> Result<Vec<u8>, String> {
    let is_cinema = matches!(
        crate::j2k::J2kProfile::from(params.profile),
        crate::j2k::J2kProfile::Cinema2k | crate::j2k::J2kProfile::Cinema4k
    );
    // a reversible encode is asked for the exact samples
    let takes_noise = is_cinema && params.irreversible;
    if !takes_noise || codestream.len() >= MINIMUM_CINEMA_CODESTREAM_BYTES {
        return Ok(codestream);
    }

    let raised = {
        let mut latest = latest_raised.lock().unwrap();
        match latest.as_ref() {
            Some((undersized, raised)) if *undersized == codestream => raised.clone(),
            _ => {
                let raised = Arc::new(OnceLock::new());
                *latest = Some((codestream.clone(), raised.clone()));
                raised
            }
        }
    };
    // threads holding the same codestream wait here for the first one's result
    raised
        .get_or_init(|| add_noise_up_to_minimum_cinema_size(codestream, params))
        .clone()
}

#[cfg(feature = "jpeg2000")]
fn add_noise_up_to_minimum_cinema_size(
    codestream: Vec<u8>,
    params: &CompressParams,
) -> Result<Vec<u8>, String> {
    // the plugin's YUV frames cannot be compressed on the CPU
    let decoded = crate::grok_decoder::decode_on_cpu(codestream.clone(), 0, 1)?;
    let (width, height, precision) = (decoded.width, decoded.height, decoded.precision);
    if rate_budget_bytes(width, height, params) < MINIMUM_CINEMA_CODESTREAM_BYTES as u64 {
        return Ok(codestream);
    }
    let clean: [Vec<i32>; 3] = decoded
        .components
        .try_into()
        .map_err(|_| "a cinema codestream decoded to more than three components".to_string())?;

    let noise_params = CompressParams {
        xyz_source_gamma: None,
        ..params.clone()
    };
    let highest = (1i32 << precision) - 1;
    let mut output_buf = Vec::new();
    for range in SMALLEST_NOISE_RANGE..NOISE_RANGE_LIMIT {
        let mut components = clean.clone();
        add_noise(&mut components, range, highest);
        let frame = RawFrame::Planar {
            components,
            width,
            height,
            precision,
            index: 0,
        };
        let padded = compress_frame_once(
            &frame,
            &noise_params,
            rate_allocation(&frame, &noise_params)?,
            &AtomicU16::new(0),
            &mut output_buf,
        )?;
        if padded.len() >= MINIMUM_CINEMA_CODESTREAM_BYTES {
            return Ok(padded);
        }
    }
    Err(format!(
        "no amount of noise brought the codestream up to {MINIMUM_CINEMA_CODESTREAM_BYTES} bytes"
    ))
}

/// The bit depth IMF App 2E picture is written at.
#[cfg(feature = "jpeg2000")]
const IMF_SAMPLE_PRECISION: u8 = 12;

/// The rsiz the codestream carries, the precision the grok image is built at
/// and how far each source sample is shifted down to reach it.
#[cfg(feature = "jpeg2000")]
fn frame_encoding_shape(
    frame: &RawFrame,
    params: &CompressParams,
) -> Result<(u16, u8, u8), String> {
    let rsiz = crate::j2k::rsiz_for_raster(params.profile, frame.width(), frame.height())?;
    // grok reduces deeper samples to the 12 bits cinema profiles require,
    // fused with its X'Y'Z' transform, so frames pass through at full precision
    let mut precision = frame.precision();
    let mut bits_to_drop = 0u8;

    if crate::j2k::J2kProfile::from(params.profile) == crate::j2k::J2kProfile::Imf {
        if params.xyz_source_gamma.is_some() {
            return Err(format!(
                "RSIZ {:#06x} is an IMF profile, whose picture is RGB, so the X'Y'Z' \
                 transform cannot be applied to it",
                params.profile
            ));
        }
        // grok writes an IMF codestream at whatever precision it is handed
        if precision < IMF_SAMPLE_PRECISION {
            return Err(format!(
                "IMF picture is written at {IMF_SAMPLE_PRECISION} bits and the frame is \
                 {precision}-bit"
            ));
        }
        bits_to_drop = precision - IMF_SAMPLE_PRECISION;
        precision = IMF_SAMPLE_PRECISION;
    }

    Ok((rsiz, precision, bits_to_drop))
}

/// A planar 32-bit grok image carrying the frame's samples shifted down by
/// `bits_to_drop`, to the nearest value under `rounds_dropped_bits`. The
/// caller unrefs it.
#[cfg(feature = "grok-ffi")]
unsafe fn build_grok_image(
    frame: &RawFrame,
    precision: u8,
    bits_to_drop: u8,
    rounds_dropped_bits: bool,
) -> Result<*mut grokj2k_sys::grk_image, String> {
    use grokj2k_sys::*;
    use std::ptr;

    let width = frame.width();
    let height = frame.height();
    let half = if rounds_dropped_bits && bits_to_drop > 0 {
        1i32 << (bits_to_drop - 1)
    } else {
        0
    };
    // rounding the highest samples up would carry them past the precision
    let highest = (1i32 << precision) - 1;
    let reduced = |sample: i32| ((sample + half) >> bits_to_drop).min(highest);

    unsafe {
        // Set up image components
        let mut comps: [grk_image_comp; 3] = std::mem::zeroed();
        for comp in comps.iter_mut() {
            comp.w = width;
            comp.h = height;
            comp.dx = 1;
            comp.dy = 1;
            comp.prec = precision;
            comp.sgnd = false;
        }

        // labelled sycc, grok switches mct off for every untransformed frame
        let image = grk_image_new(
            3,
            comps.as_mut_ptr(),
            _GRK_COLOR_SPACE_GRK_CLRSPC_SRGB,
            true,
        );
        if image.is_null() {
            return Err("Failed to create Grok image".to_string());
        }

        // Fill component data based on frame format
        let w = width as usize;
        let h = height as usize;

        match frame {
            RawFrame::Planar { components, .. } => {
                for compno in 0..3u16 {
                    let comp = &*(*image).comps.add(compno as usize);
                    let comp_data = comp.data as *mut i32;
                    if comp_data.is_null() {
                        grk_object_unref(&mut (*image).obj);
                        return Err(format!("Null component data for component {compno}"));
                    }
                    let src = &components[compno as usize];
                    let stride = comp.stride as usize;
                    for y in 0..h {
                        let dst_row = comp_data.add(y * stride);
                        let src_row = &src[y * w..(y + 1) * w];
                        if bits_to_drop == 0 {
                            ptr::copy_nonoverlapping(src_row.as_ptr(), dst_row, w);
                            continue;
                        }
                        for (x, &sample) in src_row.iter().enumerate() {
                            *dst_row.add(x) = reduced(sample);
                        }
                    }
                }
            }
            RawFrame::Packed { data, order, .. } => {
                // Deinterleave rgb48 directly into Grok component buffers
                // (avoids 21MB intermediate Vec<i32> allocation per frame)
                let comp0 = &*(*image).comps.add(0);
                let comp1 = &*(*image).comps.add(1);
                let comp2 = &*(*image).comps.add(2);
                let r_data = comp0.data as *mut i32;
                let g_data = comp1.data as *mut i32;
                let b_data = comp2.data as *mut i32;
                if r_data.is_null() || g_data.is_null() || b_data.is_null() {
                    grk_object_unref(&mut (*image).obj);
                    return Err("Null component data".to_string());
                }
                let stride = comp0.stride as usize;

                let sample = |bytes: [u8; 2]| match order {
                    SampleOrder::Big => u16::from_be_bytes(bytes),
                    SampleOrder::Little => u16::from_le_bytes(bytes),
                } as i32;

                for y in 0..h {
                    let row_offset = y * stride;
                    let src_row_offset = y * w * 6;
                    for x in 0..w {
                        let off = src_row_offset + x * 6;
                        let r = sample([data[off], data[off + 1]]);
                        let g = sample([data[off + 2], data[off + 3]]);
                        let b = sample([data[off + 4], data[off + 5]]);
                        *r_data.add(row_offset + x) = reduced(r);
                        *g_data.add(row_offset + x) = reduced(g);
                        *b_data.add(row_offset + x) = reduced(b);
                    }
                }
            }
            RawFrame::PlanarYuv { format, .. } => {
                grk_object_unref(&mut (*image).obj);
                return Err(format!(
                    "a {} frame is grok's accelerator plugin's to convert and this \
                     compressor takes RGB",
                    format.pixel_format.ffmpeg_name()
                ));
            }
        }

        Ok(image)
    }
}

/// How many luma samples wide one chroma sample is in 4:2:2.
#[cfg(feature = "jpeg2000")]
pub const CHROMA_HORIZONTAL_SUBSAMPLING: u32 = 2;

// width, height and the horizontal and vertical subsampling of each plane
#[cfg(feature = "jpeg2000")]
type PlaneShape = (u32, u32, u8, u8);

#[cfg(feature = "jpeg2000")]
fn yuv422_plane_shapes(
    planes: [&[i32]; 3],
    width: u32,
    height: u32,
) -> Result<[PlaneShape; 3], String> {
    let chroma_width = width.div_ceil(CHROMA_HORIZONTAL_SUBSAMPLING);
    let shape = [
        (width, height, 1u8, 1u8),
        (chroma_width, height, CHROMA_HORIZONTAL_SUBSAMPLING as u8, 1),
        (chroma_width, height, CHROMA_HORIZONTAL_SUBSAMPLING as u8, 1),
    ];
    for (index, (plane, (plane_width, plane_height, _, _))) in planes.iter().zip(shape).enumerate()
    {
        let samples = plane_width as usize * plane_height as usize;
        if plane.len() != samples {
            return Err(format!(
                "plane {index} holds {} samples, not the {samples} a {width}x{height} 4:2:2 \
                 frame is",
                plane.len()
            ));
        }
    }
    Ok(shape)
}

/// One codestream from a 4:2:2 YCbCr frame: three planes at `precision` bits
/// with the chroma pair at half width, the shape ST 2067-21 allows for App 2E
/// CDCI picture.
///
/// Separate from [`encode_pipeline`], whose grok image is always 4:4:4, because
/// nothing in postkit converts a source to 4:2:2. It reads such essence back.
#[cfg(feature = "grok-ffi")]
pub fn compress_yuv422_frame(
    planes: [&[i32]; 3],
    width: u32,
    height: u32,
    precision: u8,
    params: &CompressParams,
) -> Result<Vec<u8>, String> {
    use grokj2k_sys::*;
    use std::ptr;

    let shape = yuv422_plane_shapes(planes, width, height)?;
    let rsiz = crate::j2k::rsiz_for_raster(params.profile, width, height)?;
    let allocation = Allocation::Ratio {
        ratio: params.compression_ratio,
        max_bytes: params.codestream_byte_cap.unwrap_or(0),
    };
    let mut output_buf = vec![0u8; width as usize * height as usize * 3 * 2];

    unsafe {
        let mut comps: [grk_image_comp; 3] = std::mem::zeroed();
        for (comp, (plane_width, plane_height, dx, dy)) in comps.iter_mut().zip(shape) {
            comp.w = plane_width;
            comp.h = plane_height;
            comp.dx = dx;
            comp.dy = dy;
            comp.prec = precision;
            comp.sgnd = false;
        }
        let image = grk_image_new(
            3,
            comps.as_mut_ptr(),
            _GRK_COLOR_SPACE_GRK_CLRSPC_SYCC,
            true,
        );
        if image.is_null() {
            return Err("Failed to create Grok image".to_string());
        }
        for (index, (plane, (plane_width, plane_height, _, _))) in
            planes.iter().zip(shape).enumerate()
        {
            let comp = &*(*image).comps.add(index);
            let data = comp.data as *mut i32;
            if data.is_null() {
                grk_object_unref(&mut (*image).obj);
                return Err(format!("Null component data for component {index}"));
            }
            let stride = comp.stride as usize;
            let plane_width = plane_width as usize;
            for row in 0..plane_height as usize {
                ptr::copy_nonoverlapping(
                    plane[row * plane_width..].as_ptr(),
                    data.add(row * stride),
                    plane_width,
                );
            }
        }

        let mut cparams = build_cparameters(params, rsiz, allocation);
        let mut stream_params: grk_stream_params = std::mem::zeroed();
        stream_params.buf = output_buf.as_mut_ptr();
        stream_params.buf_len = output_buf.len();

        let codec = grk_compress_init(&mut stream_params, &mut cparams, image);
        if codec.is_null() {
            grk_object_unref(&mut (*image).obj);
            return Err(compressor_init_failure(params));
        }
        let compressed_len = grk_compress(codec, ptr::null_mut());
        grk_object_unref(codec);
        grk_object_unref(&mut (*image).obj);
        if compressed_len == 0 {
            return Err("Grok compression returned 0 bytes".to_string());
        }
        output_buf.truncate(compressed_len as usize);
        Ok(output_buf)
    }
}

// grok refuses to start when no layer can fit its byte budget
#[cfg(feature = "grok-ffi")]
fn compressor_init_failure(params: &CompressParams) -> String {
    match params
        .codestream_byte_cap
        .or(params.target_codestream_bytes)
    {
        Some(cap) => {
            format!("grok cannot fit a frame under the {cap} byte per-frame cap: lower the bitrate")
        }
        None => "Failed to initialize Grok compressor".to_string(),
    }
}

/// The compression settings one codestream is written with.
#[cfg(feature = "grok-ffi")]
pub(crate) fn build_cparameters(
    params: &CompressParams,
    rsiz: u16,
    allocation: Allocation,
) -> grokj2k_sys::grk_cparameters {
    use grokj2k_sys::*;

    unsafe {
        let mut cparams: grk_cparameters = std::mem::zeroed();
        grk_compress_set_default_params(&mut cparams);

        cparams.cod_format = _GRK_SUPPORTED_FILE_FMT_GRK_FMT_J2K;
        cparams.numlayers = params.num_layers;
        match allocation {
            Allocation::Ratio { ratio, max_bytes } => {
                // at 1:1 the rate search still drops a pass, so ask for no allocation
                if ratio > 1.0 {
                    cparams.allocation_by_rate_distortion = true;
                    cparams.layer_rate[0] = ratio;
                }
                cparams.max_cs_size = max_bytes;
            }
            Allocation::Quality { psnr } => {
                cparams.allocation_by_quality = true;
                cparams.allocation_by_rate_distortion = false;
                cparams.layer_distortion[0] = psnr;
            }
        }
        cparams.numresolution = if rsiz == crate::j2k::CINEMA_4K_RSIZ {
            crate::j2k::CINEMA_4K_RESOLUTIONS
        } else {
            params.num_resolutions
        };
        cparams.cblockw_init = params.codeblock_size;
        cparams.cblockh_init = params.codeblock_size;
        cparams.irreversible = params.irreversible;
        cparams.mct = if params.mct { 1 } else { 0 };
        cparams.rsiz = rsiz;
        cparams.numgbits = params.num_guard_bits;
        cparams.framerate = params.grok_frame_rate();
        cparams.num_threads = params.threads_per_codec;
        if let Some(gamma) = params.xyz_source_gamma {
            cparams.apply_xyz_transform = true;
            cparams.xyz_source_gamma = gamma;
        }
        cparams.cpu_only = params.cpu_only;
        // Bv2.1 requires a TLM marker in every codestream (libdcp's
        // MISSING_JPEG2000_TLM_MARKER), and grok writes none unless asked
        cparams.write_tlm = true;

        cparams.prog_order = match params.progression {
            ProgressionOrder::Lrcp => _GRK_PROG_ORDER_GRK_LRCP,
            ProgressionOrder::Rlcp => _GRK_PROG_ORDER_GRK_RLCP,
            ProgressionOrder::Rpcl => _GRK_PROG_ORDER_GRK_RPCL,
            ProgressionOrder::Pcrl => _GRK_PROG_ORDER_GRK_PCRL,
            ProgressionOrder::Cprl => _GRK_PROG_ORDER_GRK_CPRL,
        };

        cparams
    }
}

#[cfg(feature = "grok-ffi")]
fn compress_frame_once(
    frame: &RawFrame,
    params: &CompressParams,
    allocation: Allocation,
    slope_hint: &AtomicU16,
    output_buf: &mut Vec<u8>,
) -> Result<Vec<u8>, String> {
    use grokj2k_sys::*;
    use std::ptr;

    let (rsiz, precision, bits_to_drop) = frame_encoding_shape(frame, params)?;

    let needed = (frame.width() as usize) * (frame.height() as usize) * 3 * 2;
    if output_buf.len() < needed {
        output_buf.resize(needed, 0);
    }

    let rate_control_runs = matches!(allocation, Allocation::Ratio { ratio, .. } if ratio > 1.0);
    // grok narrows the search from the hint only for a single layer
    let carries_slope_hint = rate_control_runs && params.num_layers == 1;

    unsafe {
        let image = build_grok_image(frame, precision, bits_to_drop, false)?;
        let mut cparams = build_cparameters(params, rsiz, allocation);
        if carries_slope_hint {
            cparams.rate_control_slope_hint = slope_hint.load(Ordering::Relaxed);
        }

        let mut stream_params: grk_stream_params = std::mem::zeroed();
        stream_params.buf = output_buf.as_mut_ptr();
        stream_params.buf_len = output_buf.len();

        let codec = grk_compress_init(&mut stream_params, &mut cparams, image);
        if codec.is_null() {
            grk_object_unref(&mut (*image).obj);
            return Err(compressor_init_failure(params));
        }

        let compressed_len = grk_compress(codec, ptr::null_mut());
        if carries_slope_hint {
            slope_hint.store(grk_compress_get_slope_threshold(codec), Ordering::Relaxed);
        }
        grk_object_unref(codec);
        grk_object_unref(&mut (*image).obj);

        if compressed_len == 0 {
            return Err("Grok compression returned 0 bytes".to_string());
        }

        Ok(output_buf[..compressed_len as usize].to_vec())
    }
}

#[cfg(not(feature = "jpeg2000"))]
fn compress_frame_grok(
    _frame: &RawFrame,
    _params: &CompressParams,
    _slope_hint: &AtomicU16,
    _latest_raised: &LatestRaisedCodestream,
    _output_buf: &mut Vec<u8>,
) -> Result<Vec<u8>, String> {
    Err("no JPEG 2000 codec feature is enabled, so nothing can encode in process".to_string())
}

// ─── the accelerator plugin's in-memory batch ─────────────────────────────────

/// The frame shape one batch was begun with. Every frame submitted to it has to
/// match, and the encoder threads build their grok image from it.
#[cfg(feature = "grok-ffi")]
struct BatchInput {
    width: u32,
    height: u32,
    /// what the grok image the encoder threads build carries
    image_precision: u8,
    /// how far a source sample is shifted down to reach `image_precision`
    bits_to_drop: u8,
    rounds_dropped_bits: bool,
}

#[cfg(not(feature = "jpeg2000"))]
enum BatchInput {}

/// What the plugin's callback threads need to hand a finished codestream to the
/// writer thread. One of these is shared by every callback thread.
#[cfg(feature = "jpeg2000")]
struct BatchCollector {
    params: CompressParams,
    latest_raised: LatestRaisedCodestream,
    writer_tx: std::sync::mpsc::SyncSender<EncodedFrame>,
    error_flag: Arc<AtomicBool>,
    first_error: Arc<Mutex<String>>,
    input_queue: Arc<BoundedQueue<RawFrame>>,
}

/// How many frames the player's decode batches have handed back, which
/// `grk_plugin_accelerated_frames` leaves out.
#[cfg(feature = "jpeg2000")]
static BATCH_ACCELERATED_FRAMES: AtomicU64 = AtomicU64::new(0);

#[cfg(feature = "jpeg2000")]
pub(crate) fn count_batch_accelerated_frame() {
    BATCH_ACCELERATED_FRAMES.fetch_add(1, Ordering::Relaxed);
}

#[cfg(feature = "jpeg2000")]
impl BatchCollector {
    fn collect(&self, index: u64, codestream: Result<Vec<u8>, String>) {
        let raised = codestream
            .and_then(|data| raise_to_minimum_cinema_size(data, &self.params, &self.latest_raised));
        match raised {
            // the writer stops receiving only after it has recorded its own error
            Ok(data) => {
                let _ = self.writer_tx.send(EncodedFrame { data, index });
            }
            Err(e) => fail_pipeline(
                &self.error_flag,
                &self.first_error,
                &self.input_queue,
                format!("Encode failed frame {index}: {e}"),
            ),
        }
    }
}

/// Runs on the plugin's threads, concurrently with itself and with the encoder
/// threads still submitting.
#[cfg(feature = "grok-ffi")]
unsafe extern "C" fn batch_frame_callback(
    user: *mut std::ffi::c_void,
    frame_user: *mut std::ffi::c_void,
    codestream: *const u8,
    length: usize,
) {
    let collector = unsafe { &*(user as *const BatchCollector) };
    let index = frame_user as u64;

    let codestream = if length == 0 || codestream.is_null() {
        Err("the batch returned no codestream".to_string())
    } else {
        Ok(unsafe { std::slice::from_raw_parts(codestream, length) }.to_vec())
    };
    collector.collect(index, codestream);
}

/// One run of the accelerator plugin's in-memory batch. Dropping it after
/// [`Batch::end`] releases the parameters and the callback state the plugin
/// held for the whole batch.
#[cfg(feature = "grok-ffi")]
struct Batch {
    input: BatchInput,
    /// the plugin reads both of these until `end` returns
    _parameters: Box<grokj2k_sys::grk_cparameters>,
    _collector: Box<BatchCollector>,
    /// held until `end`, so the player stays on the CPU while this batch runs
    _lease: crate::device_lease::EncodeLease<'static>,
}

#[cfg(not(feature = "jpeg2000"))]
enum Batch {}

#[cfg(feature = "grok-ffi")]
impl Batch {
    /// Start a batch shaped by `frame`. `Ok(None)` means the plugin declined
    /// these parameters and the caller compresses each frame with its own call.
    fn begin(
        frame: &RawFrame,
        params: &CompressParams,
        writer_tx: &std::sync::mpsc::SyncSender<EncodedFrame>,
        error_flag: &Arc<AtomicBool>,
        first_error: &Arc<Mutex<String>>,
        input_queue: &Arc<BoundedQueue<RawFrame>>,
    ) -> Result<Option<Self>, String> {
        let (rsiz, mut image_precision, mut bits_to_drop) = frame_encoding_shape(frame, params)?;
        let postkit_builds_the_planes = !matches!(
            frame,
            RawFrame::PlanarYuv { .. }
                | RawFrame::Packed {
                    order: SampleOrder::Little,
                    ..
                }
        );
        let batch_precision = grok_image_precision(rsiz, image_precision);
        // the plugin takes deeper samples only together with its own X'Y'Z' transform
        let rounds_dropped_bits = postkit_builds_the_planes
            && params.xyz_source_gamma.is_none()
            && image_precision > batch_precision;
        if rounds_dropped_bits {
            bits_to_drop = image_precision - batch_precision;
            image_precision = batch_precision;
        }
        let by_rate = rate_allocation(frame, params)?;
        let mut parameters = Box::new(build_cparameters(params, rsiz, by_rate));
        let collector = Box::new(BatchCollector {
            params: params.clone(),
            latest_raised: LatestRaisedCodestream::default(),
            writer_tx: writer_tx.clone(),
            error_flag: error_flag.clone(),
            first_error: first_error.clone(),
            input_queue: input_queue.clone(),
        });

        let mut info: grokj2k_sys::grk_plugin_batch_memory_info = unsafe { std::mem::zeroed() };
        info.compress_parameters = parameters.as_mut() as *mut grokj2k_sys::grk_cparameters;
        info.width = frame.width();
        info.height = frame.height();
        info.numcomps = 3;
        info.prec = grok_image_precision(rsiz, image_precision);
        // a zeroed info already describes the planar RGB frames postkit
        // deinterleaves itself, so only a YUV or interleaved source fills
        // these in
        info.source_prec = match frame {
            RawFrame::PlanarYuv { format, .. } => {
                info.source_format = if format.pixel_format.chroma_is_half_height() {
                    grokj2k_sys::_GRK_SOURCE_FORMAT_GRK_SOURCE_YUV420P
                } else {
                    grokj2k_sys::_GRK_SOURCE_FORMAT_GRK_SOURCE_YUV422P
                };
                info.yuv_matrix = match format.matrix {
                    crate::encode::YuvMatrix::Bt601 => grokj2k_sys::_GRK_YUV_MATRIX_GRK_YUV_BT601,
                    crate::encode::YuvMatrix::Bt709 => grokj2k_sys::_GRK_YUV_MATRIX_GRK_YUV_BT709,
                    crate::encode::YuvMatrix::Bt2020 => grokj2k_sys::_GRK_YUV_MATRIX_GRK_YUV_BT2020,
                };
                info.yuv_full_range = format.full_range;
                format.pixel_format.bit_depth()
            }
            RawFrame::Packed {
                order: SampleOrder::Little,
                precision,
                ..
            } => {
                info.source_format = grokj2k_sys::_GRK_SOURCE_FORMAT_GRK_SOURCE_RGB48LE;
                *precision
            }
            _ => image_precision,
        };
        let mut xyz_on_device = false;
        info.xyz_on_device = &mut xyz_on_device;
        info.callback = Some(batch_frame_callback);
        info.user = collector.as_ref() as *const BatchCollector as *mut std::ffi::c_void;

        // the player ends its decode batch when it sees this waiting
        let lease = crate::device_lease::DEVICE_LEASE.acquire_for_encode();
        match unsafe { grokj2k_sys::grk_plugin_batch_memory_begin(info) } {
            0 => {
                tracing::info!(
                    colour_transform_on_device = xyz_on_device,
                    "grok's accelerator plugin batch is running"
                );
                Ok(Some(Self {
                    input: BatchInput {
                        width: frame.width(),
                        height: frame.height(),
                        image_precision,
                        bits_to_drop,
                        rounds_dropped_bits,
                    },
                    _parameters: parameters,
                    _collector: collector,
                    _lease: lease,
                }))
            }
            1 => {
                tracing::info!(
                    width = frame.width(),
                    height = frame.height(),
                    precision = grok_image_precision(rsiz, image_precision),
                    rsiz = format!("{rsiz:#06x}"),
                    "grok's accelerator plugin does not handle this frame shape or these \
                     compression parameters as a batch, compressing each frame with its own call"
                );
                Ok(None)
            }
            code => Err(format!(
                "grok's accelerator plugin failed to start a batch: \
                 grk_plugin_batch_memory_begin returned {code}"
            )),
        }
    }

    fn input(&self) -> &BatchInput {
        &self.input
    }

    /// Drain the batch. Every submitted frame has reached the callback when
    /// this returns.
    fn end(self) -> Result<(), String> {
        if unsafe { grokj2k_sys::grk_plugin_batch_memory_end() } {
            return Ok(());
        }
        Err("grok's accelerator plugin failed to drain the batch: \
             grk_plugin_batch_memory_end returned false"
            .to_string())
    }
}

#[cfg(not(feature = "jpeg2000"))]
impl Batch {
    fn begin(
        _frame: &RawFrame,
        _params: &CompressParams,
        _writer_tx: &std::sync::mpsc::SyncSender<EncodedFrame>,
        _error_flag: &Arc<AtomicBool>,
        _first_error: &Arc<Mutex<String>>,
        _input_queue: &Arc<BoundedQueue<RawFrame>>,
    ) -> Result<Option<Self>, String> {
        Ok(None)
    }

    fn input(&self) -> &BatchInput {
        match *self {}
    }

    fn end(self) -> Result<(), String> {
        match self {}
    }
}

/// Whether grok's accelerator plugin takes frames shaped like `shape_only`,
/// asked by beginning a batch with the run's own compression parameters and
/// ending it at once with nothing submitted. `shape_only` carries the frame's
/// size, format and precision and no bytes. The answer has to be had before the
/// decoder starts, because it decides what ffmpeg writes.
///
/// Every ask starts a batch, so a run asks at most once per candidate source.
/// `false` unless the plugin is switched on: nothing else takes these sources.
#[cfg(feature = "jpeg2000")]
pub fn plugin_takes_frame(shape_only: &RawFrame, params: &CompressParams) -> bool {
    if !plugin_enabled_for(params) {
        return false;
    }
    let (writer_tx, _writer_rx) = std::sync::mpsc::sync_channel(1);
    let error_flag = Arc::new(AtomicBool::new(false));
    let first_error = Arc::new(Mutex::new(String::new()));
    let input_queue = Arc::new(BoundedQueue::new(1));
    match Batch::begin(
        shape_only,
        params,
        &writer_tx,
        &error_flag,
        &first_error,
        &input_queue,
    ) {
        Ok(Some(batch)) => batch.end().is_ok(),
        Ok(None) => false,
        Err(e) => {
            tracing::warn!("grok's accelerator plugin could not be asked about the source: {e}");
            false
        }
    }
}

#[cfg(not(feature = "jpeg2000"))]
pub fn plugin_takes_frame(_shape_only: &RawFrame, _params: &CompressParams) -> bool {
    false
}

// grok budgets from the 12 bit image its cinema transform emits, not the frame's depth
#[cfg(feature = "jpeg2000")]
fn grok_image_precision(rsiz: u16, image_precision: u8) -> u8 {
    let cinema = matches!(
        crate::j2k::J2kProfile::from(rsiz),
        crate::j2k::J2kProfile::Cinema2k | crate::j2k::J2kProfile::Cinema4k
    );
    if cinema {
        CINEMA_SAMPLE_PRECISION
    } else {
        image_precision
    }
}

/// A grok image whose three components point straight at the frame's planes.
/// grok allocates nothing here and copies the planes inside submit, so the
/// frame can be dropped as soon as that call comes back. The caller unrefs the
/// image.
#[cfg(feature = "grok-ffi")]
unsafe fn build_yuv_grok_image(
    data: &[u8],
    format: crate::encode::YuvFrameFormat,
    width: u32,
    height: u32,
) -> Result<*mut grokj2k_sys::grk_image, String> {
    use grokj2k_sys::*;

    let layout = format.pixel_format.plane_layout(width, height);
    if data.len() < layout.frame_bytes {
        return Err(format!(
            "a {} frame at {width}x{height} is {} bytes and this one is {}",
            format.pixel_format.ffmpeg_name(),
            layout.frame_bytes,
            data.len()
        ));
    }
    let source_precision = format.pixel_format.bit_depth();
    let data_type = if format.pixel_format.bytes_per_sample() > 1 {
        _grk_data_type_GRK_INT_16
    } else {
        _grk_data_type_GRK_INT_8
    };
    let chroma_vertical_sampling = if format.pixel_format.chroma_is_half_height() {
        2
    } else {
        1
    };
    let planes = [
        (
            layout.luma_offset,
            layout.luma_width,
            layout.luma_height,
            1u8,
            1u8,
        ),
        (
            layout.blue_chroma_offset,
            layout.chroma_width,
            layout.chroma_height,
            2,
            chroma_vertical_sampling,
        ),
        (
            layout.red_chroma_offset,
            layout.chroma_width,
            layout.chroma_height,
            2,
            chroma_vertical_sampling,
        ),
    ];

    unsafe {
        let mut comps: [grk_image_comp; 3] = std::mem::zeroed();
        for (comp, (_, plane_width, plane_height, dx, dy)) in comps.iter_mut().zip(planes) {
            comp.w = plane_width;
            comp.h = plane_height;
            comp.stride = plane_width;
            comp.dx = dx;
            comp.dy = dy;
            comp.prec = source_precision;
            comp.sgnd = false;
            comp.data_type = data_type;
        }

        let image = grk_image_new(
            3,
            comps.as_mut_ptr(),
            _GRK_COLOR_SPACE_GRK_CLRSPC_SYCC,
            false,
        );
        if image.is_null() {
            return Err("Failed to create Grok image".to_string());
        }
        for (index, (offset, plane_width, plane_height, dx, dy)) in planes.into_iter().enumerate() {
            let comp = &mut *(*image).comps.add(index);
            comp.w = plane_width;
            comp.h = plane_height;
            comp.stride = plane_width;
            comp.dx = dx;
            comp.dy = dy;
            comp.prec = source_precision;
            comp.data_type = data_type;
            comp.owns_data = false;
            comp.data = data.as_ptr().add(offset) as *mut std::ffi::c_void;
        }
        Ok(image)
    }
}

/// A grok image over one interleaved rgb48le frame, the shape
/// `GRK_SOURCE_RGB48LE` takes: three components at the frame's own precision,
/// `comps[0]` pointing at the buffer with the row pitch in 16-bit samples and
/// the other two carrying no data. grok allocates nothing here and copies the
/// buffer inside submit. The caller unrefs the image.
#[cfg(feature = "grok-ffi")]
unsafe fn build_rgb48le_grok_image(
    data: &[u8],
    width: u32,
    height: u32,
    precision: u8,
) -> Result<*mut grokj2k_sys::grk_image, String> {
    use grokj2k_sys::*;

    const BYTES_PER_PIXEL: usize = 6;
    const SAMPLES_PER_PIXEL: u32 = 3;
    let frame_bytes = width as usize * height as usize * BYTES_PER_PIXEL;
    if data.len() < frame_bytes {
        return Err(format!(
            "an rgb48le frame at {width}x{height} is {frame_bytes} bytes and this one is {}",
            data.len()
        ));
    }

    unsafe {
        let mut comps: [grk_image_comp; 3] = std::mem::zeroed();
        for comp in comps.iter_mut() {
            comp.w = width;
            comp.h = height;
            comp.dx = 1;
            comp.dy = 1;
            comp.prec = precision;
            comp.sgnd = false;
            comp.data_type = _grk_data_type_GRK_INT_16;
        }

        let image = grk_image_new(
            3,
            comps.as_mut_ptr(),
            _GRK_COLOR_SPACE_GRK_CLRSPC_SRGB,
            false,
        );
        if image.is_null() {
            return Err("Failed to create Grok image".to_string());
        }
        let first = &mut *(*image).comps;
        first.stride = width * SAMPLES_PER_PIXEL;
        first.owns_data = false;
        first.data = data.as_ptr() as *mut std::ffi::c_void;
        Ok(image)
    }
}

/// Hand one frame to the running batch. Blocks while the plugin's pipeline is
/// full, which is what paces the encoder threads.
#[cfg(feature = "grok-ffi")]
fn submit_frame_to_batch(frame: &RawFrame, input: &BatchInput) -> Result<(), String> {
    if frame.width() != input.width || frame.height() != input.height {
        return Err(format!(
            "the batch was begun at {}x{} and this frame is {}x{}",
            input.width,
            input.height,
            frame.width(),
            frame.height()
        ));
    }

    unsafe {
        let image = match frame {
            RawFrame::PlanarYuv {
                data,
                format,
                width,
                height,
                ..
            } => build_yuv_grok_image(data, *format, *width, *height)?,
            RawFrame::Packed {
                data,
                order: SampleOrder::Little,
                width,
                height,
                precision,
                ..
            } => build_rgb48le_grok_image(data, *width, *height, *precision)?,
            _ => build_grok_image(
                frame,
                input.image_precision,
                input.bits_to_drop,
                input.rounds_dropped_bits,
            )?,
        };
        let frame_user = frame.index() as usize as *mut std::ffi::c_void;
        let submitted = grokj2k_sys::grk_plugin_batch_memory_submit(image, frame_user);
        grokj2k_sys::grk_object_unref(&mut (*image).obj);
        if !submitted {
            return Err("grk_plugin_batch_memory_submit refused the frame".to_string());
        }
    }
    Ok(())
}

#[cfg(not(feature = "jpeg2000"))]
fn submit_frame_to_batch(_frame: &RawFrame, input: &BatchInput) -> Result<(), String> {
    match *input {}
}

/// Initialize the Grok library. Must be called once before using the encoder.
/// Pass `num_threads = 0` to use all available CPUs for Grok's internal thread pool.
///
/// Safe to call multiple times (subsequent calls are no-ops).
#[cfg(feature = "grok-ffi")]
pub fn initialize(num_threads: u32) {
    keep_freed_heap_memory();
    unsafe {
        grokj2k_sys::grk_initialize(std::ptr::null(), num_threads, std::ptr::null_mut());
    }
}

#[cfg(all(feature = "jpeg2000", target_os = "linux", target_env = "gnu"))]
fn keep_freed_heap_memory() {
    const NEVER_TRIM: libc::c_int = -1;
    const TOP_PAD_BYTES: libc::c_int = 256 * 1024 * 1024;
    unsafe {
        libc::mallopt(libc::M_TRIM_THRESHOLD, NEVER_TRIM);
        libc::mallopt(libc::M_TOP_PAD, TOP_PAD_BYTES);
    }
}

#[cfg(all(
    feature = "jpeg2000",
    not(all(target_os = "linux", target_env = "gnu"))
))]
fn keep_freed_heap_memory() {}

#[cfg(feature = "excalibur")]
pub fn initialize(num_threads: u32) {
    keep_freed_heap_memory();
    excalibur::set_threads(num_threads as usize);
}

#[cfg(not(feature = "jpeg2000"))]
pub fn initialize(_num_threads: u32) {}

// ─── grok's accelerator plugin ────────────────────────────────────────────────

#[cfg(all(
    feature = "jpeg2000",
    any(test, target_os = "linux", target_os = "macos")
))]
#[derive(Debug, Clone)]
enum PackagedGpuPluginLayout {
    #[cfg(any(test, target_os = "linux"))]
    LinuxApplicationLibraryDirectory { application_directory_name: String },
    #[cfg(any(test, target_os = "macos"))]
    MacOsBundleExecutableDirectory,
}

#[cfg(all(feature = "jpeg2000", any(test, target_os = "linux")))]
const LINUX_GPU_PLUGIN_FILE_NAME: &str = if cfg!(feature = "excalibur") {
    "libgpup.so"
} else {
    "libgrokj2k_plugin.so"
};
#[cfg(all(feature = "jpeg2000", any(test, target_os = "linux")))]
const LINUX_LIBRARY_DIRECTORY_FROM_EXECUTABLE: &str = "../lib";
#[cfg(all(feature = "jpeg2000", any(test, target_os = "macos")))]
const MACOS_GPU_PLUGIN_FILE_NAME: &str = if cfg!(feature = "excalibur") {
    "libgpup.dylib"
} else {
    "libgrokj2k_plugin.dylib"
};
#[cfg(all(feature = "excalibur", target_os = "linux"))]
const GPU_PLUGIN_FILE_NAME: &str = LINUX_GPU_PLUGIN_FILE_NAME;
#[cfg(all(feature = "excalibur", target_os = "macos"))]
const GPU_PLUGIN_FILE_NAME: &str = MACOS_GPU_PLUGIN_FILE_NAME;
#[cfg(all(
    feature = "excalibur",
    not(any(target_os = "linux", target_os = "macos"))
))]
const GPU_PLUGIN_FILE_NAME: &str = "gpup.dll";

#[cfg(all(feature = "jpeg2000", target_os = "linux"))]
fn packaged_gpu_plugin_layout(application_directory_name: &str) -> PackagedGpuPluginLayout {
    PackagedGpuPluginLayout::LinuxApplicationLibraryDirectory {
        application_directory_name: application_directory_name.to_string(),
    }
}
#[cfg(all(feature = "jpeg2000", target_os = "macos"))]
fn packaged_gpu_plugin_layout(_application_directory_name: &str) -> PackagedGpuPluginLayout {
    PackagedGpuPluginLayout::MacOsBundleExecutableDirectory
}

#[cfg(all(
    feature = "jpeg2000",
    any(test, target_os = "linux", target_os = "macos")
))]
fn packaged_gpu_plugin_file_name(layout: &PackagedGpuPluginLayout) -> &'static str {
    match layout {
        #[cfg(any(test, target_os = "linux"))]
        PackagedGpuPluginLayout::LinuxApplicationLibraryDirectory { .. } => {
            LINUX_GPU_PLUGIN_FILE_NAME
        }
        #[cfg(any(test, target_os = "macos"))]
        PackagedGpuPluginLayout::MacOsBundleExecutableDirectory => MACOS_GPU_PLUGIN_FILE_NAME,
    }
}

#[cfg(all(
    feature = "jpeg2000",
    any(test, target_os = "linux", target_os = "macos")
))]
fn packaged_gpu_plugin_directory(
    layout: &PackagedGpuPluginLayout,
    executable: &Path,
) -> Option<PathBuf> {
    let executable_directory = executable.parent()?;
    match layout {
        #[cfg(any(test, target_os = "linux"))]
        PackagedGpuPluginLayout::LinuxApplicationLibraryDirectory {
            application_directory_name,
        } => Some(
            executable_directory
                .join(LINUX_LIBRARY_DIRECTORY_FROM_EXECUTABLE)
                .join(application_directory_name),
        ),
        // grok's own executable directory fallback reads /proc/self/exe, which macOS lacks
        #[cfg(any(test, target_os = "macos"))]
        PackagedGpuPluginLayout::MacOsBundleExecutableDirectory => {
            Some(executable_directory.to_path_buf())
        }
    }
}

#[cfg(all(feature = "jpeg2000", any(target_os = "linux", target_os = "macos")))]
pub fn set_packaged_gpu_plugin_path(application_directory_name: &str) {
    if std::env::var_os("GRK_PLUGIN_PATH").is_some() {
        return;
    }
    let Ok(executable) = std::env::current_exe() else {
        return;
    };
    let layout = packaged_gpu_plugin_layout(application_directory_name);
    let Some(plugin_directory) = packaged_gpu_plugin_directory(&layout, &executable) else {
        return;
    };
    if !plugin_directory
        .join(packaged_gpu_plugin_file_name(&layout))
        .is_file()
    {
        return;
    }
    unsafe {
        std::env::set_var("GRK_PLUGIN_PATH", plugin_directory);
    }
}

// no Windows package ships the plugin
#[cfg(not(all(feature = "jpeg2000", any(target_os = "linux", target_os = "macos"))))]
pub fn set_packaged_gpu_plugin_path(_application_directory_name: &str) {}

/// Whether the plugin is switched into grok's compress and decompress calls.
/// [`use_gpu`] and [`use_cpu`] are the only writers.
#[cfg(feature = "grok-ffi")]
static ACCELERATOR_ENABLED: AtomicBool = AtomicBool::new(false);

/// The plugin's in-memory path runs on the first device it finds, so there is
/// no device left to choose.
#[cfg(feature = "grok-ffi")]
const ACCELERATOR_DEVICE_ID: i32 = 0;

/// Run every `grk_compress` and `grk_decompress` in this process on grok's
/// accelerator device. [`initialize`] has to have run first, because that is
/// the call which loads the plugin.
///
/// grok does the routing from here on, so no encode or decode call in postkit
/// changes. The device takes the wavelet and T1 while the host keeps the
/// header, the rate allocation and the packets. Frames the plugin does not
/// handle stay on the CPU inside grok, which covers a decode at a `reduce`
/// above 0, a tiled stream and a code block style. A device failure fails the
/// call rather than falling back.
#[cfg(feature = "grok-ffi")]
pub fn use_gpu() -> Result<(), String> {
    use_gpu_with_authentication(None, None, 0)
}

pub const GPU_LICENSE_VARIABLE: &str = "POSTKIT_GPU_LICENSE";
pub const GPU_REGISTRATION_URL_VARIABLE: &str = "POSTKIT_GPU_REGISTRATION_URL";

// the GPU tests and benches run where no preferences file holds the licence
pub fn use_gpu_from_environment() -> Result<(), String> {
    let license = std::env::var(GPU_LICENSE_VARIABLE).ok();
    let registration_url = std::env::var(GPU_REGISTRATION_URL_VARIABLE).ok();
    use_gpu_with_authentication(license.as_deref(), registration_url.as_deref(), 0)
}

#[cfg(feature = "jpeg2000")]
const GPU_PLUGIN_INIT_FAILURE_PREFIX: &str = "GPU plugin: init failed (code ";

#[cfg(feature = "jpeg2000")]
const GPU_PLUGIN_INIT_FAILURES: &[(&str, &str)] = &[
    (
        "1",
        "the license server rejected this Grok license: it is unknown, revoked or expired",
    ),
    ("2", "the license server could not be reached"),
    ("3", "this Grok license is in use on another machine"),
    ("4", "the license server reported an error"),
    ("5", "the license server sent an unrecognised answer"),
    ("6", "no Grok license is set"),
    (
        "7",
        "the license server's answer is not a valid license token",
    ),
    ("8", "the license token failed its signature check"),
    ("9", "the license token was issued for another machine"),
    ("10", "the license token does not match this request"),
    (
        "11",
        "the license token has expired, or this machine's clock is wrong",
    ),
    ("12", "the registration URL is refused: it must use https"),
    (
        "13",
        "this machine could not generate random bytes for the license request",
    ),
];

#[cfg(feature = "jpeg2000")]
fn gpu_plugin_failure_text(plugin_message: &str) -> String {
    let failure = plugin_message
        .strip_prefix(GPU_PLUGIN_INIT_FAILURE_PREFIX)
        .and_then(|rest| rest.strip_suffix(')'))
        .and_then(|code| {
            GPU_PLUGIN_INIT_FAILURES
                .iter()
                .find(|(known, _)| *known == code)
        });
    match failure {
        Some((code, text)) => format!("{text} (plugin code {code})"),
        None => format!("grok's accelerator plugin refused to initialise: {plugin_message}"),
    }
}

#[cfg(feature = "grok-ffi")]
pub fn use_gpu_with_authentication(
    license: Option<&str>,
    registration_url: Option<&str>,
    encode_threads: u32,
) -> Result<(), String> {
    let license = license
        .filter(|value| !value.is_empty())
        .map(std::ffi::CString::new)
        .transpose()
        .map_err(|_| "the Grok license contains a null byte".to_string())?;
    let registration_url = registration_url
        .filter(|value| !value.is_empty())
        .map(std::ffi::CString::new)
        .transpose()
        .map_err(|_| "the Grok registration URL contains a null byte".to_string())?;
    let mut init_info: grokj2k_sys::grk_plugin_init_info = unsafe { std::mem::zeroed() };
    init_info.device_id = ACCELERATOR_DEVICE_ID;
    init_info.verbose = false;
    init_info.license = license
        .as_ref()
        .map_or(std::ptr::null(), |value| value.as_ptr());
    init_info.server = registration_url
        .as_ref()
        .map_or(std::ptr::null(), |value| value.as_ptr());
    #[cfg(grok_plugin_num_threads)]
    {
        init_info.num_threads = encode_threads;
    }
    #[cfg(not(grok_plugin_num_threads))]
    let _ = encode_threads;
    let (initialised, plugin_messages) =
        capture_grok_warnings(|| unsafe { grokj2k_sys::grk_plugin_init(init_info) });
    if !initialised {
        if plugin_messages.is_empty() {
            return Err(
                "grok's accelerator plugin did not initialise. initialize() \
                 looks for libgrokj2k_plugin under GRK_PLUGIN_PATH, then in the working \
                 directory, then next to the executable, and searches nowhere at all when \
                 GRK_NO_PLUGIN is set."
                    .to_string(),
            );
        }
        return Err(plugin_messages
            .iter()
            .map(|message| gpu_plugin_failure_text(message))
            .collect::<Vec<_>>()
            .join(". "));
    }
    unsafe { grokj2k_sys::grk_plugin_set_enabled(true) };
    ACCELERATOR_ENABLED.store(true, Ordering::Relaxed);
    Ok(())
}

#[cfg(feature = "grok-ffi")]
static CAPTURED_GROK_WARNINGS: Mutex<Vec<String>> = Mutex::new(Vec::new());

#[cfg(feature = "grok-ffi")]
unsafe fn grok_message_text(message: *const std::os::raw::c_char) -> Option<String> {
    if message.is_null() {
        return None;
    }
    let text = unsafe { std::ffi::CStr::from_ptr(message) }
        .to_string_lossy()
        .trim()
        .to_string();
    (!text.is_empty()).then_some(text)
}

#[cfg(feature = "grok-ffi")]
unsafe extern "C" fn capture_grok_warning(
    message: *const std::os::raw::c_char,
    _: *mut std::ffi::c_void,
) {
    let Some(text) = (unsafe { grok_message_text(message) }) else {
        return;
    };
    CAPTURED_GROK_WARNINGS
        .lock()
        .expect("grok warning capture lock")
        .push(text);
}

#[cfg(feature = "grok-ffi")]
unsafe extern "C" fn print_grok_error(
    message: *const std::os::raw::c_char,
    _: *mut std::ffi::c_void,
) {
    if let Some(text) = unsafe { grok_message_text(message) } {
        eprintln!("grok: {text}");
    }
}

#[cfg(feature = "grok-ffi")]
fn capture_grok_warnings<T>(action: impl FnOnce() -> T) -> (T, Vec<String>) {
    CAPTURED_GROK_WARNINGS
        .lock()
        .expect("grok warning capture lock")
        .clear();
    let mut handlers: grokj2k_sys::grk_msg_handlers = unsafe { std::mem::zeroed() };
    handlers.warn_callback = Some(capture_grok_warning);
    handlers.error_callback = Some(capture_grok_warning);
    unsafe { grokj2k_sys::grk_set_msg_handlers(handlers) };
    let result = action();
    // grok prints nothing without a handler, the plugin's device errors included
    let mut errors_to_stderr: grokj2k_sys::grk_msg_handlers = unsafe { std::mem::zeroed() };
    errors_to_stderr.error_callback = Some(print_grok_error);
    unsafe { grokj2k_sys::grk_set_msg_handlers(errors_to_stderr) };
    let messages = std::mem::take(
        &mut *CAPTURED_GROK_WARNINGS
            .lock()
            .expect("grok warning capture lock"),
    );
    (result, messages)
}

/// Send every frame back to the CPU. The plugin stays loaded and [`use_gpu`]
/// switches it in again. Safe to call when no plugin was ever loaded.
#[cfg(feature = "grok-ffi")]
pub fn use_cpu() {
    unsafe { grokj2k_sys::grk_plugin_set_enabled(false) };
    ACCELERATOR_ENABLED.store(false, Ordering::Relaxed);
}

/// Whether [`use_gpu`] has succeeded and [`use_cpu`] has not undone it.
#[cfg(feature = "grok-ffi")]
pub fn gpu_active() -> bool {
    ACCELERATOR_ENABLED.load(Ordering::Relaxed)
}

#[cfg(feature = "jpeg2000")]
pub(crate) fn plugin_enabled_for(params: &CompressParams) -> bool {
    gpu_active() && !params.cpu_only
}

/// How many compress and decompress calls the device has run since the process
/// started. grok counts every compress and the decompresses it routed one at a
/// time, and postkit counts the frames the player's decode batches return.
#[cfg(feature = "grok-ffi")]
pub fn accelerated_frames() -> u64 {
    let routed = unsafe { grokj2k_sys::grk_plugin_accelerated_frames() };
    routed + BATCH_ACCELERATED_FRAMES.load(Ordering::Relaxed)
}

#[cfg(not(feature = "jpeg2000"))]
pub fn use_gpu() -> Result<(), String> {
    Err("this build has no JPEG 2000 codec for the GPU to work with".to_string())
}

#[cfg(not(feature = "jpeg2000"))]
pub fn use_gpu_with_authentication(
    _license: Option<&str>,
    _registration_url: Option<&str>,
    _encode_threads: u32,
) -> Result<(), String> {
    Err("this build has no JPEG 2000 codec for the GPU to work with".to_string())
}

#[cfg(not(feature = "jpeg2000"))]
pub fn use_cpu() {}

#[cfg(not(feature = "jpeg2000"))]
pub fn gpu_active() -> bool {
    false
}

#[cfg(not(feature = "jpeg2000"))]
pub(crate) fn plugin_enabled_for(_params: &CompressParams) -> bool {
    false
}

#[cfg(not(feature = "jpeg2000"))]
pub fn accelerated_frames() -> u64 {
    0
}

/// Number of `frame_{:08}.j2c` files forming a contiguous prefix (0,1,2,...) in
/// `dir`. This is the count of frames a resumable encode can safely skip.
pub fn contiguous_encoded_frames(dir: &Path) -> u64 {
    let mut n = 0u64;
    while dir.join(format!("frame_{n:08}.j2c")).is_file() {
        n += 1;
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "jpeg2000")]
    #[test]
    fn plugin_init_failure_codes_read_as_their_cause() {
        assert_eq!(
            gpu_plugin_failure_text("GPU plugin: init failed (code 3)"),
            "this Grok license is in use on another machine (plugin code 3)"
        );
        assert_eq!(
            gpu_plugin_failure_text("GPU plugin: init failed (code 99)"),
            "grok's accelerator plugin refused to initialise: GPU plugin: init failed (code 99)"
        );
        assert_eq!(
            gpu_plugin_failure_text("the device is gone"),
            "grok's accelerator plugin refused to initialise: the device is gone"
        );
    }

    #[cfg(feature = "jpeg2000")]
    fn packaged_gpu_plugin_path(
        layout: PackagedGpuPluginLayout,
        executable: &str,
    ) -> Option<PathBuf> {
        packaged_gpu_plugin_directory(&layout, Path::new(executable))
            .map(|directory| directory.join(packaged_gpu_plugin_file_name(&layout)))
    }

    #[cfg(feature = "jpeg2000")]
    #[test]
    fn a_linux_package_keeps_the_plugin_in_the_application_library_directory() {
        assert_eq!(
            packaged_gpu_plugin_path(
                PackagedGpuPluginLayout::LinuxApplicationLibraryDirectory {
                    application_directory_name: "dcpwizard".to_string(),
                },
                "/usr/bin/dcpwizard",
            ),
            Some(Path::new("/usr/bin/../lib/dcpwizard").join(LINUX_GPU_PLUGIN_FILE_NAME))
        );
    }

    #[cfg(feature = "jpeg2000")]
    #[test]
    fn a_macos_bundle_keeps_the_plugin_beside_the_executable() {
        assert_eq!(
            packaged_gpu_plugin_path(
                PackagedGpuPluginLayout::MacOsBundleExecutableDirectory,
                "/Applications/DCP Wizard.app/Contents/MacOS/dcpwizard-gui",
            ),
            Some(
                Path::new("/Applications/DCP Wizard.app/Contents/MacOS")
                    .join(MACOS_GPU_PLUGIN_FILE_NAME)
            )
        );
    }

    /// A planar YUV frame is shifted nowhere after the plugin converts it, so
    /// the depth it converts to has to be the depth the code stream carries.
    #[cfg(feature = "jpeg2000")]
    #[test]
    fn the_yuv_conversion_writes_the_code_stream_depth() {
        assert_eq!(PLANAR_YUV_SAMPLE_PRECISION, CINEMA_SAMPLE_PRECISION);
        assert_eq!(PLANAR_YUV_SAMPLE_PRECISION, IMF_SAMPLE_PRECISION);
    }

    #[test]
    fn contiguous_frames_counts_prefix_and_stops_at_gap() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        assert_eq!(contiguous_encoded_frames(p), 0);
        for i in 0..3 {
            std::fs::write(p.join(format!("frame_{i:08}.j2c")), b"x").unwrap();
        }
        assert_eq!(contiguous_encoded_frames(p), 3);
        // a gap (missing frame 3) then frame 4 must not extend the prefix.
        std::fs::write(p.join(format!("frame_{:08}.j2c", 4)), b"x").unwrap();
        assert_eq!(contiguous_encoded_frames(p), 3);
    }

    #[test]
    fn test_bounded_queue_basic() {
        let queue: Arc<BoundedQueue<u32>> = Arc::new(BoundedQueue::new(3));
        assert!(queue.push(1));
        assert!(queue.push(2));
        assert!(queue.push(3));
        assert_eq!(queue.pop(), Some(1)); // fifo, oldest first
        assert!(queue.push(4));
        queue.close();
    }

    #[test]
    fn test_bounded_queue_close_unblocks() {
        let queue: Arc<BoundedQueue<u32>> = Arc::new(BoundedQueue::new(1));
        queue.push(1);
        let q2 = queue.clone();
        let handle = std::thread::spawn(move || q2.push(2));
        std::thread::sleep(std::time::Duration::from_millis(50));
        queue.close();
        let result = handle.join().unwrap();
        assert!(!result); // push should return false after close
    }

    fn one_red_packed_frame() -> RawFrame {
        RawFrame::Packed {
            data: [65535u16, 0, 0]
                .iter()
                .flat_map(|c| c.to_be_bytes())
                .collect(),
            order: SampleOrder::Big,
            width: 1,
            height: 1,
            precision: 16,
            index: 0,
        }
    }

    #[test]
    fn a_frame_transform_converts_packed_frames_and_refuses_the_rest() {
        let transform = crate::colour::DcdmTransform::to_xyz(crate::colour::ColourSpace::P3)
            .expect("P3 transform");
        let transform = Arc::new(crate::colour::FrameColourTransform::ToXyz(transform));
        let prep = SourcePreparation {
            colour_transform: Some(Arc::clone(&transform)),
            ..SourcePreparation::default()
        };
        let mut packed = one_red_packed_frame();
        prep.apply(&mut packed, 0, false).unwrap();
        let RawFrame::Packed { data, .. } = &packed else {
            panic!("frame changed shape");
        };
        let want = transform.pixel([65535, 0, 0], u16::MAX);
        assert_eq!(u16::from_be_bytes([data[0], data[1]]), want[0]);

        // converting twice would be silently wrong colour, so it fails instead
        assert!(prep.apply(&mut packed, 0, true).is_err());

        let mut planar = RawFrame::Planar {
            components: [vec![0i32], vec![0], vec![0]],
            width: 1,
            height: 1,
            precision: 16,
            index: 0,
        };
        assert!(prep.apply(&mut planar, 0, false).is_err());
    }

    #[test]
    fn empty_source_preparation_leaves_the_frame_alone() {
        let prep = SourcePreparation::default();
        let mut packed = one_red_packed_frame();
        prep.apply(&mut packed, 0, true).unwrap();
        let RawFrame::Packed { data, .. } = &packed else {
            panic!("frame changed shape");
        };
        assert_eq!(u16::from_be_bytes([data[0], data[1]]), 65535);
    }

    #[test]
    fn a_burn_lands_before_the_colour_transform() {
        use crate::subtitle_formats::{StyledCue, StyledRun, VAlign};
        use crate::subtitle_raster::{BurnStyle, SubtitleBurn};

        // A bitmap cue covering the whole 1x1 frame with opaque red, so the
        // burn result is known without a font.
        let dir = tempfile::tempdir().unwrap();
        let png = dir.path().join("cue.png");
        write_solid_png(&png, [255, 0, 0, 255]);
        let mut cue = StyledCue::text(0, 1000, vec![StyledRun::plain("")]);
        cue.runs.clear();
        cue.image = Some(png);
        cue.valign = Some(VAlign::Top);
        cue.vposition = Some(0.0);
        let burn = SubtitleBurn::new(vec![cue], None, BurnStyle::default(), 24.0).unwrap();

        let transform = crate::colour::DcdmTransform::to_xyz(crate::colour::ColourSpace::P3)
            .expect("P3 transform");
        let transform = Arc::new(crate::colour::FrameColourTransform::ToXyz(transform));
        let prep = SourcePreparation {
            subtitle_burn: Some(Arc::new(burn)),
            colour_transform: Some(Arc::clone(&transform)),
            ..SourcePreparation::default()
        };
        let mut frame = RawFrame::Packed {
            data: vec![0u8; 6],
            order: SampleOrder::Big,
            width: 1,
            height: 1,
            precision: 16,
            index: 0,
        };
        prep.apply(&mut frame, 0, false).unwrap();
        let RawFrame::Packed { data, .. } = &frame else {
            panic!("frame changed shape");
        };
        // Burnt red, then converted: the reverse order would give the red
        // straight through, unconverted.
        let want = transform.pixel([65535, 0, 0], u16::MAX);
        assert_eq!(u16::from_be_bytes([data[0], data[1]]), want[0]);
        assert_eq!(u16::from_be_bytes([data[2], data[3]]), want[1]);
        assert_eq!(u16::from_be_bytes([data[4], data[5]]), want[2]);
        assert_ne!(
            want,
            [65535, 0, 0],
            "P3 red must move, or the test proves nothing"
        );

        // A burn alone is fine alongside the compressor's own transform: the
        // text is composited in display RGB and grok converts it with the rest.
        let burn_only = SourcePreparation {
            subtitle_burn: prep.subtitle_burn.clone(),
            ..SourcePreparation::default()
        };
        let mut frame = RawFrame::Packed {
            data: vec![0u8; 6],
            order: SampleOrder::Big,
            width: 1,
            height: 1,
            precision: 16,
            index: 0,
        };
        burn_only.apply(&mut frame, 0, true).unwrap();
        let RawFrame::Packed { data, .. } = &frame else {
            panic!("frame changed shape");
        };
        assert_eq!(u16::from_be_bytes([data[0], data[1]]), 65535);
    }

    #[test]
    fn a_burn_is_timed_from_the_first_output_frame() {
        use crate::subtitle_formats::{StyledCue, StyledRun, VAlign};
        use crate::subtitle_raster::{BurnStyle, SubtitleBurn};

        let dir = tempfile::tempdir().unwrap();
        let png = dir.path().join("cue.png");
        write_solid_png(&png, [255, 0, 0, 255]);
        // on screen from frame 24 at 24 fps
        let mut cue = StyledCue::text(1000, 2000, vec![StyledRun::plain("")]);
        cue.runs.clear();
        cue.image = Some(png);
        cue.valign = Some(VAlign::Top);
        cue.vposition = Some(0.0);
        let prep = SourcePreparation {
            subtitle_burn: Some(Arc::new(
                SubtitleBurn::new(vec![cue], None, BurnStyle::default(), 24.0).unwrap(),
            )),
            ..SourcePreparation::default()
        };
        let red_after = |first_output_frame: u64| {
            let mut frame = RawFrame::Packed {
                data: vec![0u8; 6],
                order: SampleOrder::Big,
                width: 1,
                height: 1,
                precision: 16,
                index: 4,
            };
            prep.apply(&mut frame, first_output_frame, true).unwrap();
            let RawFrame::Packed { data, .. } = frame else {
                panic!("frame changed shape");
            };
            u16::from_be_bytes([data[0], data[1]])
        };
        assert_eq!(red_after(0), 0, "frame 4 is before the cue");
        assert_eq!(
            red_after(20),
            65535,
            "frame 4 of a clip placed at 20 is frame 24"
        );
    }

    fn write_solid_png(path: &Path, colour: [u8; 4]) {
        let file = std::fs::File::create(path).unwrap();
        let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), 1, 1);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&colour)
            .unwrap();
    }

    /// A cue drawn from a one-pixel PNG stretched over the whole frame, so the
    /// burnt result is a known colour without a font.
    fn full_frame_bitmap_cue(path: &Path, colour: [u8; 4]) -> crate::subtitle_formats::StyledCue {
        use crate::subtitle_formats::{StyledCue, VAlign};

        write_solid_png(path, colour);
        let mut cue = StyledCue::text(0, 1000, Vec::new());
        cue.image = Some(path.to_path_buf());
        cue.valign = Some(VAlign::Top);
        cue.vposition = Some(0.0);
        cue
    }

    fn one_pixel_black_frame() -> RawFrame {
        RawFrame::Packed {
            data: vec![0u8; 6],
            order: SampleOrder::Big,
            width: 1,
            height: 1,
            precision: 16,
            index: 0,
        }
    }

    fn packed_pixel(frame: &RawFrame) -> [u16; 3] {
        let RawFrame::Packed { data, .. } = frame else {
            panic!("frame changed shape");
        };
        [
            u16::from_be_bytes([data[0], data[1]]),
            u16::from_be_bytes([data[2], data[3]]),
            u16::from_be_bytes([data[4], data[5]]),
        ]
    }

    /// The mark goes on last, so where the two overlap the mark is what shows.
    #[test]
    fn a_watermark_lands_over_the_subtitles() {
        use crate::subtitle_raster::{BurnStyle, SubtitleBurn};

        let dir = tempfile::tempdir().unwrap();
        let full_frame_burn = |name: &str, colour: [u8; 4]| {
            let cue = full_frame_bitmap_cue(&dir.path().join(name), colour);
            Arc::new(SubtitleBurn::new(vec![cue], None, BurnStyle::default(), 24.0).unwrap())
        };
        let red = full_frame_burn("subtitle.png", [255, 0, 0, 255]);
        let green = full_frame_burn("watermark.png", [0, 255, 0, 255]);

        let prep = SourcePreparation {
            subtitle_burn: Some(Arc::clone(&red)),
            watermark: Some(Arc::clone(&green)),
            ..SourcePreparation::default()
        };
        let mut frame = one_pixel_black_frame();
        prep.apply(&mut frame, 0, false).unwrap();
        assert_eq!(
            packed_pixel(&frame),
            [0, 65535, 0],
            "the watermark has to be composited after the subtitles"
        );

        // the same two the other way round, so the assertion above is about the
        // fields and not about which burn happens to be opaque
        let reversed = SourcePreparation {
            subtitle_burn: Some(green),
            watermark: Some(red),
            ..SourcePreparation::default()
        };
        let mut frame = one_pixel_black_frame();
        reversed.apply(&mut frame, 0, false).unwrap();
        assert_eq!(packed_pixel(&frame), [65535, 0, 0]);
    }

    /// Frame the band assertions are made on: wide enough for a few glyphs,
    /// short enough to stay cheap.
    const MARK_FRAME_WIDTH: u32 = 320;
    const MARK_FRAME_HEIGHT: u32 = 128;
    /// Text height and distance from the bottom edge the mark is drawn at, as
    /// fractions of the frame height, so the band below holds all of it.
    const MARK_FONT_SIZE_RATIO: f32 = 0.1;
    const MARK_MARGIN_RATIO: f32 = 0.05;

    /// The first row the mark can reach: the text box is one line height tall
    /// and sits `MARK_MARGIN_RATIO` above the bottom edge.
    fn first_marked_row() -> usize {
        let line = MARK_FONT_SIZE_RATIO * crate::subtitle_raster::DEFAULT_LINE_HEIGHT_RATIO;
        ((1.0 - MARK_MARGIN_RATIO - line) * MARK_FRAME_HEIGHT as f32).floor() as usize
    }

    /// Rows in a planar component that differ between two frames.
    fn changed_rows(before: &[i32], after: &[i32]) -> Vec<usize> {
        (0..MARK_FRAME_HEIGHT as usize)
            .filter(|row| {
                let start = row * MARK_FRAME_WIDTH as usize;
                let end = start + MARK_FRAME_WIDTH as usize;
                before[start..end] != after[start..end]
            })
            .collect()
    }

    /// A planar 12-bit frame is what an existing DCP's picture decodes to, and
    /// the mark has to reach it without touching the picture around it.
    #[test]
    fn a_watermark_draws_in_its_band_of_a_planar_frame_and_nowhere_else() {
        use crate::subtitle_formats::{StyledCue, StyledRun, VAlign};
        use crate::subtitle_raster::{BurnEffect, BurnStyle, SubtitleBurn};

        const PRECISION: u8 = 12;
        /// A mid-grey picture, so the mark can be brighter and the shift back
        /// down has something to round.
        const PICTURE_VALUE: i32 = 2048;

        let mut cue = StyledCue::text(
            0,
            u64::MAX,
            vec![StyledRun::plain("PROPERTY OF THE STUDIO")],
        );
        cue.valign = Some(VAlign::Bottom);
        let style = BurnStyle {
            font_size_ratio: MARK_FONT_SIZE_RATIO,
            margin_ratio: MARK_MARGIN_RATIO,
            effect: BurnEffect::None,
            ..BurnStyle::default()
        };
        let mark = SubtitleBurn::new(vec![cue], None, style, 24.0).expect("a system font");
        let prep = SourcePreparation {
            watermark: Some(Arc::new(mark)),
            ..SourcePreparation::default()
        };

        let samples = (MARK_FRAME_WIDTH as usize) * (MARK_FRAME_HEIGHT as usize);
        let source = vec![PICTURE_VALUE; samples];
        let mut frame = RawFrame::Planar {
            components: [source.clone(), source.clone(), source.clone()],
            width: MARK_FRAME_WIDTH,
            height: MARK_FRAME_HEIGHT,
            precision: PRECISION,
            index: 0,
        };
        prep.apply(&mut frame, 0, true).unwrap();
        let RawFrame::Planar { components, .. } = &frame else {
            panic!("frame changed shape");
        };

        // a packed frame is rgb48 by convention, so one calling itself 12-bit is
        // refused rather than burnt at the wrong depth
        let mut packed_12_bit = RawFrame::Packed {
            data: vec![0u8; 6],
            order: SampleOrder::Big,
            width: 1,
            height: 1,
            precision: PRECISION,
            index: 0,
        };
        let refused = prep.apply(&mut packed_12_bit, 0, true).unwrap_err();
        assert!(refused.contains("packed 16-bit"), "got: {refused}");

        for component in components {
            let rows = changed_rows(&source, component);
            assert!(
                !rows.is_empty(),
                "the mark drew nothing: no row of the frame changed"
            );
            assert!(
                rows.iter().all(|row| *row >= first_marked_row()),
                "the mark drew on rows {rows:?}, above the band starting at {}",
                first_marked_row()
            );
            let brightest = component.iter().max().copied().unwrap_or(0);
            assert!(
                brightest > PICTURE_VALUE,
                "white text on mid-grey has to raise a sample above {PICTURE_VALUE}, got                  {brightest}"
            );
            let highest = (1i32 << PRECISION) - 1;
            assert!(
                brightest <= highest,
                "a {PRECISION}-bit sample cannot exceed {highest}, got {brightest}"
            );
        }
    }

    #[test]
    fn test_compress_params_default() {
        let params = CompressParams::default();
        assert_eq!(params.compression_ratio, 10.0);
        assert_eq!(params.num_resolutions, 6);
        assert_eq!(params.codeblock_size, 32);
        assert_eq!(params.profile, 0x0003);
    }

    #[cfg(feature = "jpeg2000")]
    #[test]
    fn test_single_frame_compress_speed() {
        // Load a real TIFF frame and benchmark single-frame compress
        let frame_path = std::path::PathBuf::from(std::env::var("HOME").unwrap_or_default())
            .join("dom_distribution/sintel_frames/frame_000001.tiff");
        if !frame_path.exists() {
            eprintln!("Skipping: no test frame at {}", frame_path.display());
            return;
        }

        let tf = crate::grok::load_tiff(&frame_path).expect("load_tiff");
        let frame = RawFrame::Planar {
            components: tf.components,
            width: tf.width,
            height: tf.height,
            precision: tf.precision,
            index: 0,
        };

        initialize(0);
        let params = CompressParams::default();
        let mut output_buf = vec![0u8; (frame.width() as usize) * (frame.height() as usize) * 6];

        let start = std::time::Instant::now();
        let n = 10;
        for _ in 0..n {
            let result = compress_frame_grok(
                &frame,
                &params,
                &AtomicU16::new(0),
                &LatestRaisedCodestream::default(),
                &mut output_buf,
            );
            assert!(result.is_ok(), "compress failed: {:?}", result.err());
        }
        let elapsed = start.elapsed();
        let fps = n as f64 / elapsed.as_secs_f64();
        eprintln!(
            "Single-thread: {} frames in {:.2}s = {:.1} fps ({:.0}ms/frame)",
            n,
            elapsed.as_secs_f64(),
            fps,
            elapsed.as_secs_f64() / n as f64 * 1000.0
        );
    }

    #[cfg(feature = "jpeg2000")]
    #[test]
    fn cinema_profile_survives_16_bit_input() {
        // cinema profiles require 12-bit samples, grok reduces deeper input
        // itself (needs grok >= 20.3.10)
        let (w, h) = (128u32, 128u32);
        let frame = RawFrame::Packed {
            data: vec![0x80u8; (w * h * 6) as usize],
            order: SampleOrder::Big,
            width: w,
            height: h,
            precision: 16,
            index: 0,
        };
        initialize(0);
        let mut buf = Vec::new();
        let bytes = compress_frame_grok(
            &frame,
            &CompressParams::default(),
            &AtomicU16::new(0),
            &LatestRaisedCodestream::default(),
            &mut buf,
        )
        .unwrap();
        // SOC ff4f, SIZ ff51, Lsiz u16, then Rsiz u16
        assert_eq!(&bytes[..4], &[0xff, 0x4f, 0xff, 0x51]);
        let rsiz = u16::from_be_bytes([bytes[6], bytes[7]]);
        assert_eq!(rsiz, 0x0003, "cinema 2k profile was stripped");
    }

    #[cfg(feature = "jpeg2000")]
    fn grey_frame(width: u32, height: u32) -> RawFrame {
        RawFrame::Packed {
            data: vec![0x80u8; (width * height * 6) as usize],
            order: SampleOrder::Big,
            width,
            height,
            precision: 16,
            index: 0,
        }
    }

    #[cfg(feature = "jpeg2000")]
    #[test]
    fn a_4k_frame_is_written_under_the_cinema_4k_profile() {
        // grok refuses a 4K frame under the 2K profile
        initialize(0);
        let mut buf = Vec::new();
        let bytes = compress_frame_grok(
            &grey_frame(4096, 2160),
            &CompressParams::default(),
            &AtomicU16::new(0),
            &LatestRaisedCodestream::default(),
            &mut buf,
        )
        .expect("a 4K frame compresses under the default profile");
        let rsiz = u16::from_be_bytes([bytes[6], bytes[7]]);
        assert_eq!(rsiz, crate::j2k::CINEMA_4K_RSIZ);
        // the decomposition level count is 9 bytes past the COD marker
        let cod = bytes
            .windows(2)
            .position(|w| w == [0xff, 0x52])
            .expect("COD marker");
        let decomposition_levels = bytes[cod + 9];
        assert_eq!(
            decomposition_levels,
            crate::j2k::CINEMA_4K_RESOLUTIONS - 1,
            "DCI 4K carries six decomposition levels"
        );
    }

    #[cfg(feature = "jpeg2000")]
    #[test]
    fn a_4k_codestream_decodes_back_at_full_resolution() {
        initialize(0);
        let mut buf = Vec::new();
        let bytes = compress_frame_grok(
            &grey_frame(4096, 2160),
            &CompressParams::default(),
            &AtomicU16::new(0),
            &LatestRaisedCodestream::default(),
            &mut buf,
        )
        .expect("a 4K frame compresses");
        let decoded =
            crate::grok_decoder::decode(bytes.to_vec(), 0).expect("a 4K codestream decodes");
        assert_eq!((decoded.width, decoded.height), (4096, 2160));
        assert_eq!(decoded.components.len(), 3);
        assert_eq!(decoded.components[0].len(), 4096 * 2160);
    }

    #[cfg(feature = "jpeg2000")]
    #[test]
    fn a_frame_past_4k_is_refused_by_name() {
        initialize(0);
        let mut buf = Vec::new();
        let error = compress_frame_grok(
            &grey_frame(4097, 2160),
            &CompressParams::default(),
            &AtomicU16::new(0),
            &LatestRaisedCodestream::default(),
            &mut buf,
        )
        .expect_err("no cinema profile holds a frame wider than 4096");
        assert!(error.contains("4097x2160"), "{error}");
    }

    // 230 Mbit/s at 24 fps, the shipped default, in bytes per frame
    #[cfg(feature = "jpeg2000")]
    const DEFAULT_TARGET_BYTES: u64 = 1_197_917;

    #[cfg(feature = "jpeg2000")]
    const FEATURE_FPS: u32 = 24;

    // below this a rate allocation is spending fewer bits than it was asked for
    #[cfg(feature = "jpeg2000")]
    const TARGET_FLOOR: f64 = 0.97;

    #[cfg(feature = "jpeg2000")]
    fn compress_one_2k_frame_at_the_target(precision: u8, target: u64) -> u64 {
        let frame = noise_frame(0, 2048, 1080, precision);
        initialize(0);
        let params = CompressParams {
            target_codestream_bytes: Some(target),
            edit_rate: crate::encode::FrameRate::whole(FEATURE_FPS),
            ..CompressParams::default()
        };
        let mut buf = Vec::new();
        compress_frame_grok(
            &frame,
            &params,
            &AtomicU16::new(0),
            &LatestRaisedCodestream::default(),
            &mut buf,
        )
        .unwrap()
        .len() as u64
    }

    #[cfg(feature = "jpeg2000")]
    #[test]
    fn the_default_bitrate_target_stays_under_the_dci_cap() {
        // noise is incompressible enough to hit the rate ceiling on every frame
        let bytes = compress_one_2k_frame_at_the_target(16, DEFAULT_TARGET_BYTES);
        let cap = crate::j2k::dci_codestream_byte_cap(FEATURE_FPS);
        assert!(bytes <= cap, "{bytes} bytes exceeds the {cap} byte DCI cap");
        assert!(
            bytes <= DEFAULT_TARGET_BYTES,
            "{bytes} bytes exceeds the {DEFAULT_TARGET_BYTES} byte target"
        );
        let reached = bytes as f64 / DEFAULT_TARGET_BYTES as f64;
        assert!(
            reached >= TARGET_FLOOR,
            "{bytes} bytes is only {reached} of the {DEFAULT_TARGET_BYTES} byte target"
        );
    }

    #[cfg(feature = "jpeg2000")]
    #[test]
    fn a_12_bit_frame_hits_the_same_target_as_a_16_bit_one() {
        // grok cuts a deeper cinema frame to 12 bits itself, so the target has
        // to be measured against the image it ends up with either way
        let at_16 = compress_one_2k_frame_at_the_target(16, DEFAULT_TARGET_BYTES);
        let at_12 = compress_one_2k_frame_at_the_target(12, DEFAULT_TARGET_BYTES);
        let difference = (at_12 as f64 - at_16 as f64).abs() / at_16 as f64;
        assert!(
            difference < 0.02,
            "12-bit landed at {at_12} bytes and 16-bit at {at_16}"
        );
    }

    #[cfg(feature = "jpeg2000")]
    #[test]
    fn an_imf_frame_hits_the_bitrate_target_on_one_codec_thread() {
        // an IMF codestream is one tile part per component, and grok's rate
        // search once budgeted the first tile part alone at one thread
        let frame = noise_frame(0, 2048, 1080, 12);
        initialize(0);
        let params = CompressParams {
            profile: crate::j2k::imf_rsiz(
                crate::j2k::ImfProfile::Imf2k,
                crate::j2k::ImfLevels {
                    main_level: 5,
                    sub_level: 2,
                },
            ),
            target_codestream_bytes: Some(DEFAULT_TARGET_BYTES),
            edit_rate: crate::encode::FrameRate::whole(FEATURE_FPS),
            threads_per_codec: 1,
            ..CompressParams::default()
        };
        let mut buf = Vec::new();
        let bytes = compress_frame_grok(
            &frame,
            &params,
            &AtomicU16::new(0),
            &LatestRaisedCodestream::default(),
            &mut buf,
        )
        .unwrap()
        .len() as u64;
        assert!(
            bytes <= DEFAULT_TARGET_BYTES,
            "{bytes} bytes exceeds the {DEFAULT_TARGET_BYTES} byte target"
        );
        let reached = bytes as f64 / DEFAULT_TARGET_BYTES as f64;
        assert!(
            reached >= TARGET_FLOOR,
            "{bytes} bytes is only {reached} of the {DEFAULT_TARGET_BYTES} byte target"
        );
    }

    #[cfg(feature = "excalibur")]
    fn a_lossless_run_keeps_every_sample(cpu_only: bool) {
        const FRAMES: u64 = 3;
        for (width, height) in [(1920u32, 1080u32), (3840, 2160)] {
            let rsiz =
                crate::j2k::imf_reversible_rsiz(width, height, f64::from(FEATURE_FPS)).unwrap();
            let output = tempfile::tempdir().unwrap();
            let mut next = 0u64;
            initialize(0);
            let result = encode_pipeline(
                output.path(),
                &CompressParams {
                    cpu_only,
                    ..CompressParams::for_profile(rsiz)
                },
                FRAMES,
                &Arc::new(AtomicBool::new(false)),
                &Arc::new(PhaseClocks::default()),
                |_| {
                    let frame = (next < FRAMES).then(|| noise_frame(next, width, height, 12));
                    next += 1;
                    frame
                },
                |_| {},
            );
            assert!(result.success, "{}", result.error);

            let mut paths: Vec<_> = std::fs::read_dir(output.path())
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .collect();
            paths.sort();
            assert_eq!(paths.len() as u64, FRAMES);
            for (index, path) in paths.iter().enumerate() {
                let codestream = std::fs::read(path).unwrap();
                assert!(
                    codestream.len() <= crate::j2k::codestream_read_buffer(width, height).len()
                );
                let header = crate::j2k::parse_j2k_header(&codestream).unwrap();
                assert_eq!(header.profile, rsiz);
                assert!(!header.irreversible_transform);
                let decoded = crate::grok_decoder::decode(codestream, 0).unwrap();
                let RawFrame::Packed { data, .. } = noise_frame(index as u64, width, height, 12)
                else {
                    unreachable!("a noise frame is packed");
                };
                let lost = data
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .enumerate()
                    .filter(|(sample, bytes)| {
                        let source = i32::from(u16::from_be_bytes(**bytes));
                        decoded.components[sample % 3][sample / 3] != source
                    })
                    .count();
                assert_eq!(
                    lost, 0,
                    "{width}x{height} frame {index} lost {lost} samples"
                );
            }
        }
    }

    #[cfg(feature = "excalibur")]
    #[test]
    fn a_reversible_imf_profile_is_lossless_on_the_cpu() {
        a_lossless_run_keeps_every_sample(true);
    }

    #[cfg(feature = "excalibur-gpu")]
    #[test]
    fn a_reversible_imf_profile_is_lossless_on_the_device() {
        use_gpu_from_environment().unwrap();
        let before = accelerated_frames();
        a_lossless_run_keeps_every_sample(false);
        let device_frames = accelerated_frames() - before;
        use_cpu();
        assert!(device_frames > 0, "no frame was encoded on the device");
    }

    #[cfg(feature = "grok-ffi")]
    #[test]
    fn a_frame_encoded_with_the_previous_frames_slope_hint_holds_the_target() {
        initialize(0);
        let params = CompressParams {
            profile: crate::j2k::imf_rsiz(
                crate::j2k::ImfProfile::Imf2k,
                crate::j2k::ImfLevels {
                    main_level: 5,
                    sub_level: 2,
                },
            ),
            target_codestream_bytes: Some(DEFAULT_TARGET_BYTES),
            edit_rate: crate::encode::FrameRate::whole(FEATURE_FPS),
            threads_per_codec: 1,
            ..CompressParams::default()
        };
        let slope_hint = AtomicU16::new(0);
        let mut buf = Vec::new();
        compress_frame_grok(
            &noise_frame(0, 2048, 1080, 12),
            &params,
            &slope_hint,
            &LatestRaisedCodestream::default(),
            &mut buf,
        )
        .unwrap();
        assert_ne!(
            slope_hint.load(Ordering::Relaxed),
            0,
            "a rate allocated frame reported no slope threshold"
        );
        let bytes = compress_frame_grok(
            &noise_frame(1, 2048, 1080, 12),
            &params,
            &slope_hint,
            &LatestRaisedCodestream::default(),
            &mut buf,
        )
        .unwrap()
        .len() as u64;
        assert!(
            bytes <= DEFAULT_TARGET_BYTES,
            "{bytes} bytes exceeds the {DEFAULT_TARGET_BYTES} byte target"
        );
        let reached = bytes as f64 / DEFAULT_TARGET_BYTES as f64;
        assert!(
            reached >= TARGET_FLOOR,
            "{bytes} bytes is only {reached} of the {DEFAULT_TARGET_BYTES} byte target"
        );
    }

    #[cfg(feature = "grok-ffi")]
    #[test]
    fn a_hint_one_above_the_bracket_floor_holds_the_target() {
        initialize(0);
        let params = CompressParams {
            profile: crate::j2k::imf_rsiz(
                crate::j2k::ImfProfile::Imf2k,
                crate::j2k::ImfLevels {
                    main_level: 5,
                    sub_level: 2,
                },
            ),
            target_codestream_bytes: Some(DEFAULT_TARGET_BYTES),
            edit_rate: crate::encode::FrameRate::whole(FEATURE_FPS),
            threads_per_codec: 1,
            ..CompressParams::default()
        };
        let frame = noise_frame(0, 2048, 1080, 12);
        let slope_hint = AtomicU16::new(0);
        let mut buf = Vec::new();
        let baseline = compress_frame_grok(
            &frame,
            &params,
            &slope_hint,
            &LatestRaisedCodestream::default(),
            &mut buf,
        )
        .unwrap()
        .len() as u64;
        let threshold = slope_hint.load(Ordering::Relaxed);
        assert!(
            threshold > 1024,
            "a threshold of {threshold} leaves no room below the hint bracket, so the bracket cannot be tested"
        );
        for offset in [-513i32, -512, -511, -510, -1, 0, 1, 510, 511, 512, 513] {
            let Ok(hint) = u16::try_from(i32::from(threshold) + offset) else {
                continue;
            };
            slope_hint.store(hint, Ordering::Relaxed);
            let bytes = compress_frame_grok(
                &frame,
                &params,
                &slope_hint,
                &LatestRaisedCodestream::default(),
                &mut buf,
            )
            .unwrap()
            .len() as u64;
            assert_eq!(
                bytes, baseline,
                "offset {offset} hint {hint} gave {bytes} bytes instead of the {baseline} byte baseline"
            );
            assert!(
                bytes <= DEFAULT_TARGET_BYTES,
                "offset {offset} hint {hint} gave {bytes} bytes, over the {DEFAULT_TARGET_BYTES} byte target"
            );
            let reported = slope_hint.load(Ordering::Relaxed);
            assert_eq!(
                reported, threshold,
                "offset {offset} hint {hint} reported a threshold of {reported} instead of {threshold}"
            );
        }
    }

    #[cfg(feature = "jpeg2000")]
    #[test]
    fn overlapping_pipelines_share_the_inline_pool() {
        // pipelines resize grok's global pool; unguarded, one pipeline's exit
        // destroys the executor another's codecs are running on (segfault).
        let dir = tempfile::tempdir().unwrap();
        initialize(0);
        let handles: Vec<_> = (0..4)
            .map(|i| {
                let out = dir.path().join(format!("p{i}"));
                std::thread::spawn(move || {
                    let (w, h) = (128u32, 128u32);
                    let cancel = Arc::new(AtomicBool::new(false));
                    let mut left = 3u64;
                    let phase_clocks = Arc::new(PhaseClocks::default());
                    let result = encode_pipeline(
                        &out,
                        &CompressParams::default(),
                        3,
                        &cancel,
                        &phase_clocks,
                        |_| {
                            if left == 0 {
                                return None;
                            }
                            left -= 1;
                            Some(RawFrame::Packed {
                                data: vec![0x80u8; (w * h * 6) as usize],
                                order: SampleOrder::Big,
                                width: w,
                                height: h,
                                precision: 16,
                                index: 3 - left - 1,
                            })
                        },
                        |_| {},
                    );
                    assert!(result.success, "pipeline {i} failed: {}", result.error);
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
    }

    /// The producer blocks pushing into the full queue while the encoder
    /// threads compress, and a cancel makes those threads leave without
    /// draining it.
    #[cfg(feature = "jpeg2000")]
    #[test]
    fn a_cancel_releases_a_producer_blocked_on_the_full_queue() {
        // encode_pipeline queues at most 32 frames
        const FRAMES_PAST_THE_QUEUE: usize = 40;
        const RETURN_WITHIN: std::time::Duration = std::time::Duration::from_secs(60);
        const STALL: std::time::Duration = std::time::Duration::from_millis(500);
        const FRAME_BYTES: usize = 2048 * 1080 * 6;
        let params = CompressParams::default();
        let cancel_at_frame =
            (FRAMES_PAST_THE_QUEUE + encode_thread_count(params.encode_threads)) as u64;
        let dir = tempfile::tempdir().unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let produced = Arc::new(AtomicU64::new(0));
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        initialize(0);
        let output_dir = dir.path().to_path_buf();
        let pipeline_cancel = cancel.clone();
        let pipeline_produced = produced.clone();
        std::thread::spawn(move || {
            let phase_clocks = Arc::new(PhaseClocks::default());
            let result = encode_pipeline(
                &output_dir,
                &params,
                u64::MAX,
                &pipeline_cancel,
                &phase_clocks,
                |_| {
                    let index = pipeline_produced.fetch_add(1, Ordering::Relaxed);
                    Some(RawFrame::Packed {
                        data: vec![0u8; FRAME_BYTES],
                        order: SampleOrder::Big,
                        width: 2048,
                        height: 1080,
                        precision: 16,
                        index,
                    })
                },
                |_| {},
            );
            let _ = done_tx.send(result);
        });
        // The producer cannot set cancel itself: once the queue is full it is
        // blocked in push and the callback does not run.
        let started = std::time::Instant::now();
        let mut last = 0u64;
        let mut last_change = started;
        loop {
            let n = produced.load(Ordering::Relaxed);
            if n >= cancel_at_frame {
                break;
            }
            if n != last {
                last = n;
                last_change = std::time::Instant::now();
            } else if n >= 4 && last_change.elapsed() >= STALL {
                break;
            }
            assert!(
                started.elapsed() < RETURN_WITHIN / 2,
                "the producer never handed over a frame"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        cancel.store(true, Ordering::Relaxed);
        let result = done_rx
            .recv_timeout(RETURN_WITHIN)
            .expect("the pipeline never returned after the cancel");
        assert_eq!(result.error, "Cancelled");
        assert!(
            produced.load(Ordering::Relaxed) > result.frames_encoded,
            "the queue held no frames when the cancel came, so nothing was blocked"
        );
    }

    /// One 128x128 frame of noise, incompressible enough that every frame lands
    /// at about the rate ceiling rather than a few header bytes.
    #[cfg(feature = "jpeg2000")]
    fn noise_frame(index: u64, width: u32, height: u32, precision: u8) -> RawFrame {
        let mut state = 7u32.wrapping_add(index as u32).wrapping_mul(2654435761);
        let mask = (1u32 << precision) - 1;
        let mut data = Vec::with_capacity((width * height * 6) as usize);
        for _ in 0..(width * height * 3) {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            data.extend_from_slice(&(((state >> 8) & mask) as u16).to_be_bytes());
        }
        RawFrame::Packed {
            data,
            order: SampleOrder::Big,
            width,
            height,
            precision,
            index,
        }
    }

    #[cfg(feature = "jpeg2000")]
    fn encode_noise_frames(output_dir: &Path, total: u64, cap: Option<u64>) -> PipelineResult {
        encode_noise_frames_at_the_target(output_dir, total, cap, None)
    }

    #[cfg(feature = "jpeg2000")]
    fn encode_noise_frames_at_the_target(
        output_dir: &Path,
        total: u64,
        cap: Option<u64>,
        target: Option<u64>,
    ) -> PipelineResult {
        let (width, height) = (128u32, 128u32);
        let cancel = Arc::new(AtomicBool::new(false));
        let phase_clocks = Arc::new(PhaseClocks::default());
        let mut next = 0u64;
        initialize(0);
        encode_pipeline_with_mxf_feed(
            output_dir,
            &CompressParams {
                codestream_byte_cap: cap,
                target_codestream_bytes: target,
                ..CompressParams::default()
            },
            total,
            &cancel,
            &phase_clocks,
            None,
            cap,
            |_| {
                if next == total {
                    return None;
                }
                let frame = noise_frame(next, width, height, 16);
                next += 1;
                Some(frame)
            },
            |_| {},
        )
    }

    #[cfg(feature = "jpeg2000")]
    fn largest_codestream(dir: &Path) -> u64 {
        written_codestreams(dir)
            .iter()
            .map(|path| std::fs::metadata(path).unwrap().len())
            .max()
            .unwrap()
    }

    #[cfg(feature = "jpeg2000")]
    fn written_codestreams(dir: &Path) -> Vec<PathBuf> {
        let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "j2c"))
            .collect();
        paths.sort();
        paths
    }

    #[cfg(feature = "jpeg2000")]
    #[test]
    fn the_cap_holds_every_codestream() {
        const TOTAL: u64 = 64;
        let dir = tempfile::tempdir().unwrap();

        // encode one frame first, so the cap is below what these frames
        // compress to by construction instead of by a guessed number
        let reference = dir.path().join("reference");
        let result = encode_noise_frames(&reference, 1, None);
        assert!(result.success, "reference encode failed: {}", result.error);
        let one_frame = largest_codestream(&reference);
        let cap = one_frame / 2;
        assert!(
            cap > 0,
            "a 128x128 noise frame compressed to {one_frame} bytes"
        );

        let capped = dir.path().join("capped");
        let result = encode_noise_frames(&capped, TOTAL, Some(cap));
        assert!(result.success, "capped encode failed: {}", result.error);
        assert_eq!(written_codestreams(&capped).len() as u64, TOTAL);
        let largest = largest_codestream(&capped);
        assert!(
            largest <= cap,
            "a codestream reached {largest} over the {cap} byte cap"
        );
    }

    #[cfg(feature = "jpeg2000")]
    #[test]
    fn a_target_over_the_cap_still_holds_the_cap() {
        const TOTAL: u64 = 8;
        let dir = tempfile::tempdir().unwrap();

        let reference = dir.path().join("reference");
        let result = encode_noise_frames(&reference, 1, None);
        assert!(result.success, "reference encode failed: {}", result.error);
        let cap = largest_codestream(&reference) / 2;

        let capped = dir.path().join("capped");
        let result = encode_noise_frames_at_the_target(&capped, TOTAL, Some(cap), Some(cap * 4));
        assert!(result.success, "capped encode failed: {}", result.error);
        assert_eq!(written_codestreams(&capped).len() as u64, TOTAL);
        let largest = largest_codestream(&capped);
        assert!(
            largest <= cap,
            "a codestream reached {largest} over the {cap} byte cap, with a {} byte target",
            cap * 4
        );
    }

    // a codestream's own markers already run past this
    #[cfg(feature = "jpeg2000")]
    const UNMEETABLE_CAP: u64 = 100;

    #[cfg(feature = "jpeg2000")]
    #[test]
    fn a_cap_grok_cannot_meet_fails_the_run() {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("capped");
        let result = encode_noise_frames(&output, 8, Some(UNMEETABLE_CAP));
        assert!(!result.success, "a 100 byte cap has to fail the encode");
        // grok emits over a cap it cannot reach, so the writer's own guard is
        // what stops the run
        assert!(
            result.error.contains(&format!(
                "{UNMEETABLE_CAP} byte per-frame cap: lower the bitrate"
            )),
            "wrong refusal: {}",
            result.error
        );
    }

    #[cfg(feature = "jpeg2000")]
    #[test]
    fn a_target_grok_cannot_meet_fails_the_run() {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("targeted");
        let result = encode_noise_frames_at_the_target(&output, 8, None, Some(UNMEETABLE_CAP));
        assert!(!result.success, "a 100 byte target has to fail the encode");
        assert!(
            result.error.contains(&format!(
                "{UNMEETABLE_CAP} byte per-frame cap: lower the bitrate"
            )),
            "wrong refusal: {}",
            result.error
        );
    }

    #[cfg(feature = "jpeg2000")]
    #[test]
    fn an_imf_encode_at_a_bitrate_writes_no_codestream_over_it() {
        // one codec thread, where grok once wrote about three times the target
        const TOTAL: u64 = 2;
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("imf");
        let params = CompressParams {
            profile: crate::j2k::imf_rsiz(
                crate::j2k::ImfProfile::Imf2k,
                crate::j2k::ImfLevels {
                    main_level: 5,
                    sub_level: 2,
                },
            ),
            target_codestream_bytes: Some(DEFAULT_TARGET_BYTES),
            edit_rate: crate::encode::FrameRate::whole(FEATURE_FPS),
            ..CompressParams::default()
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let phase_clocks = Arc::new(PhaseClocks::default());
        let mut next = 0u64;
        initialize(0);
        let result = encode_pipeline_with_mxf_feed(
            &output,
            &params,
            TOTAL,
            &cancel,
            &phase_clocks,
            None,
            None,
            |_| {
                if next >= TOTAL {
                    return None;
                }
                next += 1;
                Some(noise_frame(next - 1, 2048, 1080, 12))
            },
            |_| {},
        );
        assert!(result.success, "imf encode failed: {}", result.error);
        assert_eq!(written_codestreams(&output).len() as u64, TOTAL);
        let largest = largest_codestream(&output);
        assert!(
            largest <= DEFAULT_TARGET_BYTES,
            "a codestream reached {largest} over the {DEFAULT_TARGET_BYTES} byte target"
        );
    }

    #[cfg(feature = "jpeg2000")]
    #[test]
    fn a_generous_cap_encodes_the_same_frames_as_no_cap() {
        const TOTAL: u64 = 8;
        let dir = tempfile::tempdir().unwrap();

        let uncapped = dir.path().join("uncapped");
        let result = encode_noise_frames(&uncapped, TOTAL, None);
        assert!(result.success, "uncapped encode failed: {}", result.error);
        let uncapped_frames = written_codestreams(&uncapped);
        assert_eq!(uncapped_frames.len() as u64, TOTAL);

        let largest = uncapped_frames
            .iter()
            .map(|path| std::fs::metadata(path).unwrap().len())
            .max()
            .unwrap();

        let capped = dir.path().join("capped");
        let result = encode_noise_frames(&capped, TOTAL, Some(largest * 2));
        assert!(result.success, "capped encode failed: {}", result.error);
        assert_eq!(result.frames_encoded, TOTAL);
        let capped_frames = written_codestreams(&capped);
        assert_eq!(capped_frames.len() as u64, TOTAL);
        for (with_cap, without) in capped_frames.iter().zip(&uncapped_frames) {
            assert_eq!(
                std::fs::read(with_cap).unwrap(),
                std::fs::read(without).unwrap(),
                "{} differs from {}",
                with_cap.display(),
                without.display()
            );
        }
    }

    #[cfg(feature = "jpeg2000")]
    fn flat_frame(width: u32, height: u32, byte: u8) -> RawFrame {
        RawFrame::Packed {
            data: vec![byte; (width * height * 6) as usize],
            order: SampleOrder::Big,
            width,
            height,
            precision: 16,
            index: 0,
        }
    }

    #[cfg(feature = "jpeg2000")]
    fn compress_flat_frame_both_ways(frame: &RawFrame) -> (Vec<u8>, Vec<u8>) {
        initialize(0);
        let params = CompressParams {
            target_codestream_bytes: Some(DEFAULT_TARGET_BYTES),
            ..CompressParams::default()
        };
        let mut buf = Vec::new();
        let unpadded =
            compress_frame_at_any_size(frame, &params, &AtomicU16::new(0), &mut buf).unwrap();
        let padded = compress_frame_grok(
            frame,
            &params,
            &AtomicU16::new(0),
            &LatestRaisedCodestream::default(),
            &mut buf,
        )
        .unwrap();
        (unpadded, padded)
    }

    #[cfg(feature = "jpeg2000")]
    #[test]
    fn a_black_cinema_frame_is_raised_to_the_minimum_size() {
        for (width, height) in [(2048u32, 1080u32), (2048, 858), (4096, 2160)] {
            let (unpadded, padded) = compress_flat_frame_both_ways(&flat_frame(width, height, 0));
            assert!(
                unpadded.len() < MINIMUM_CINEMA_CODESTREAM_BYTES,
                "a black {width}x{height} frame is {} bytes before any noise",
                unpadded.len()
            );
            assert!(
                padded.len() >= MINIMUM_CINEMA_CODESTREAM_BYTES,
                "a black {width}x{height} frame is {} bytes",
                padded.len()
            );

            let decoded = crate::grok_decoder::decode(padded, 0).unwrap();
            assert_eq!((decoded.width, decoded.height), (width, height));
            let brightest = decoded.components.iter().flatten().max().unwrap();
            assert!(
                *brightest <= HIGHEST_NOISE_ON_BLACK,
                "the noise reached {brightest} on a black frame"
            );
        }
    }

    #[cfg(feature = "jpeg2000")]
    #[test]
    fn a_frame_at_the_highest_sample_value_is_raised_to_the_minimum_size() {
        let (_, padded) = compress_flat_frame_both_ways(&flat_frame(2048, 1080, 0xff));
        assert!(
            padded.len() >= MINIMUM_CINEMA_CODESTREAM_BYTES,
            "a saturated frame is {} bytes",
            padded.len()
        );
    }

    #[cfg(feature = "grok-ffi")]
    #[test]
    fn dropped_bits_round_to_the_nearest_value_and_stop_at_the_highest() {
        const BITS_TO_DROP: u8 = 4;
        let samples: [u16; 3] = [0x0007, 0x0008, 0xffff];
        let frame = RawFrame::Packed {
            data: samples.iter().flat_map(|s| s.to_be_bytes()).collect(),
            order: SampleOrder::Big,
            width: 1,
            height: 1,
            precision: 16,
            index: 0,
        };
        initialize(0);
        let first_sample_of_each_component = |rounds_dropped_bits| unsafe {
            let image = build_grok_image(
                &frame,
                CINEMA_SAMPLE_PRECISION,
                BITS_TO_DROP,
                rounds_dropped_bits,
            )
            .unwrap();
            let samples: Vec<i32> = (0..3)
                .map(|component| *((*(*image).comps.add(component)).data as *const i32))
                .collect();
            grokj2k_sys::grk_object_unref(&mut (*image).obj);
            samples
        };
        assert_eq!(first_sample_of_each_component(true), [0, 1, 4095]);
        assert_eq!(first_sample_of_each_component(false), [0, 0, 4095]);
    }

    // noise below this on a 12-bit black frame cannot be seen
    #[cfg(feature = "jpeg2000")]
    const HIGHEST_NOISE_ON_BLACK: i32 = 8;

    #[cfg(feature = "jpeg2000")]
    fn compress_flat_frame_after(byte: u8, latest_raised: &LatestRaisedCodestream) -> Vec<u8> {
        initialize(0);
        let params = CompressParams {
            target_codestream_bytes: Some(DEFAULT_TARGET_BYTES),
            ..CompressParams::default()
        };
        compress_frame_grok(
            &flat_frame(2048, 1080, byte),
            &params,
            &AtomicU16::new(0),
            latest_raised,
            &mut Vec::new(),
        )
        .unwrap()
    }

    #[cfg(feature = "jpeg2000")]
    #[test]
    fn a_repeated_small_frame_is_raised_once() {
        let latest_raised = LatestRaisedCodestream::default();
        let first = compress_flat_frame_after(0, &latest_raised);
        let raised_by_first = latest_raised.lock().unwrap().as_ref().unwrap().1.clone();

        let second = compress_flat_frame_after(0, &latest_raised);
        let raised_by_second = latest_raised.lock().unwrap().as_ref().unwrap().1.clone();

        assert!(Arc::ptr_eq(&raised_by_first, &raised_by_second));
        assert_eq!(first, second);
        assert!(first.len() >= MINIMUM_CINEMA_CODESTREAM_BYTES);
    }

    #[cfg(feature = "jpeg2000")]
    #[test]
    fn a_different_small_frame_is_not_given_the_previous_frames_codestream() {
        let latest_raised = LatestRaisedCodestream::default();
        compress_flat_frame_after(0, &latest_raised);
        let saturated = compress_flat_frame_after(0xff, &latest_raised);

        let decoded = crate::grok_decoder::decode(saturated, 0).unwrap();
        let darkest = decoded.components.iter().flatten().min().unwrap();
        assert!(
            *darkest > HIGHEST_NOISE_ON_BLACK,
            "a saturated frame decoded to {darkest} after a black one"
        );
    }

    #[cfg(feature = "jpeg2000")]
    #[test]
    fn a_frame_whose_rate_budget_is_under_the_minimum_keeps_its_size() {
        initialize(0);
        let frame = flat_frame(2048, 1080, 0);
        let params = CompressParams {
            target_codestream_bytes: Some(MINIMUM_CINEMA_CODESTREAM_BYTES as u64 / 2),
            ..CompressParams::default()
        };
        let mut buf = Vec::new();
        let unpadded =
            compress_frame_at_any_size(&frame, &params, &AtomicU16::new(0), &mut buf).unwrap();
        let bytes = compress_frame_grok(
            &frame,
            &params,
            &AtomicU16::new(0),
            &LatestRaisedCodestream::default(),
            &mut buf,
        )
        .unwrap();
        assert_eq!(bytes, unpadded);
    }

    #[cfg(feature = "jpeg2000")]
    #[test]
    fn a_reversible_cinema_frame_keeps_its_exact_samples() {
        initialize(0);
        let params = CompressParams {
            irreversible: false,
            compression_ratio: 1.0,
            ..CompressParams::default()
        };
        let mut buf = Vec::new();
        let bytes = compress_frame_grok(
            &flat_frame(2048, 1080, 0),
            &params,
            &AtomicU16::new(0),
            &LatestRaisedCodestream::default(),
            &mut buf,
        )
        .unwrap();
        let decoded = crate::grok_decoder::decode(bytes, 0).unwrap();
        assert!(
            decoded
                .components
                .iter()
                .flatten()
                .all(|sample| *sample == 0)
        );
    }

    #[cfg(feature = "jpeg2000")]
    #[test]
    fn the_xyz_transform_linearises_with_the_source_gamma() {
        initialize(0);
        // every 16-bit sample of flat_frame(.., 0x80) is 0x8080
        let code = f64::from(0x8080u16) / f64::from(u16::MAX);
        let dci_coefficient = 48.0 / 52.37;
        let luminance_row_sum = 0.212_672_9 + 0.715_152_2 + 0.072_175;
        for gamma in [2.2f32, 2.4] {
            let params = CompressParams {
                irreversible: false,
                compression_ratio: 1.0,
                xyz_source_gamma: Some(gamma),
                ..CompressParams::default()
            };
            let mut buf = Vec::new();
            let bytes = compress_frame_grok(
                &flat_frame(2048, 1080, 0x80),
                &params,
                &AtomicU16::new(0),
                &LatestRaisedCodestream::default(),
                &mut buf,
            )
            .unwrap();
            let decoded = crate::grok_decoder::decode(bytes, 0).unwrap();
            let linear_y = code.powf(f64::from(gamma)) * luminance_row_sum * dci_coefficient;
            let expected = (linear_y.powf(1.0 / 2.6) * 4095.0).round() as i32;
            assert!(
                decoded.components[1]
                    .iter()
                    .all(|sample| (sample - expected).abs() <= 1),
                "gamma {gamma}: Y' {} against {expected}",
                decoded.components[1][0]
            );
        }
    }

    #[cfg(feature = "jpeg2000")]
    #[test]
    fn the_xyz_transform_fills_a_sixteen_bit_codestream() {
        initialize(0);
        let encoded_luminance = |profile| {
            let params = CompressParams {
                irreversible: false,
                compression_ratio: 1.0,
                xyz_source_gamma: Some(2.2),
                profile,
                ..CompressParams::default()
            };
            let bytes = compress_frame_grok(
                &flat_frame(2048, 1080, 0x80),
                &params,
                &AtomicU16::new(0),
                &LatestRaisedCodestream::default(),
                &mut Vec::new(),
            )
            .unwrap();
            let decoded = crate::grok_decoder::decode(bytes, 0).unwrap();
            let highest = f64::from((1u32 << decoded.precision) - 1);
            (
                decoded.precision,
                f64::from(decoded.components[1][0]) / highest,
            )
        };
        let (cinema_precision, cinema) = encoded_luminance(crate::j2k::CINEMA_2K_RSIZ);
        let (plain_precision, plain) = encoded_luminance(0);
        assert_eq!((cinema_precision, plain_precision), (12, 16));
        assert!((cinema - plain).abs() < 0.001, "{cinema} against {plain}");
    }

    #[cfg(feature = "jpeg2000")]
    #[test]
    fn an_imf_frame_is_left_at_its_size() {
        initialize(0);
        let frame = flat_frame(1920, 1080, 0);
        let params = CompressParams {
            profile: crate::j2k::imf_rsiz(
                crate::j2k::ImfProfile::Imf2k,
                crate::j2k::ImfLevels {
                    main_level: 5,
                    sub_level: 2,
                },
            ),
            ..CompressParams::default()
        };
        let mut buf = Vec::new();
        let bytes = compress_frame_grok(
            &frame,
            &params,
            &AtomicU16::new(0),
            &LatestRaisedCodestream::default(),
            &mut buf,
        )
        .unwrap();
        assert!(
            bytes.len() < MINIMUM_CINEMA_CODESTREAM_BYTES,
            "a black IMF frame is {} bytes",
            bytes.len()
        );
    }

    #[cfg(not(feature = "jpeg2000"))]
    #[test]
    fn test_compress_requires_a_codec() {
        let frame = RawFrame::Packed {
            data: vec![0; 6],
            order: SampleOrder::Big,
            width: 1,
            height: 1,
            precision: 16,
            index: 0,
        };
        let mut output = Vec::new();

        let error = compress_frame_grok(
            &frame,
            &CompressParams::default(),
            &AtomicU16::new(0),
            &LatestRaisedCodestream::default(),
            &mut output,
        )
        .expect_err("compression should require a codec");
        assert!(error.contains("no JPEG 2000 codec feature"));
    }
}
