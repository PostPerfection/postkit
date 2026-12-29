use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Instant;

use super::decode_capacity::DecodeCapacity;
use super::stereo::StereoHalf;
use super::timeline::DisplayRender;
use super::{Command, RgbaFrame};
use crate::grok_decoder::DecodedFrame;
use crate::preview::{self, Display, FrameRender, Rgb8Frame};

// one grok thread per decode, the pool is the parallelism
const SINGLE_DECODE_THREAD: u32 = 1;
const FALLBACK_WORKER_COUNT: usize = 4;
const LOOKAHEAD_FRAMES_PER_WORKER: usize = 2;
const RGB_COMPONENT_COUNT: usize = 3;
const DISPLAY_PRECISION_BITS: u8 = 8;

pub(super) struct DecodeJob {
    pub generation: u64,
    pub frame_index: u64,
    pub codestream: Vec<u8>,
    pub reduce: u8,
    pub render: DisplayRender,
    pub mxf: PathBuf,
    // the X'Y'Z' transform current when the scheduler asked for the frame
    pub display: Arc<Display>,
    // one eye of a frame that shows both
    pub stereo: Option<StereoHalf>,
    // a DCP frame's colour comes out at 16 bits for a host framebuffer of 10 bits or more
    pub deep_colour: bool,
}

pub(super) enum CachedFrame {
    Decoded(Arc<RgbaFrame>),
    Failed(String),
}

struct CachedResult {
    frame: CachedFrame,
    reduce: u8,
    generation: u64,
    // a later result at another scale keeps the time the first one arrived
    decoded_since: Option<Instant>,
}

pub(super) struct FrameCache {
    // a seek moves this on, a decode scale change does not
    dropped_before: u64,
    // results from earlier generations were made with the display transform or stereo output before the current one
    rerendered_from: u64,
    frames: BTreeMap<u64, CachedResult>,
}

impl FrameCache {
    fn new() -> Self {
        FrameCache {
            dropped_before: 0,
            rerendered_from: 0,
            frames: BTreeMap::new(),
        }
    }

    pub fn restart(&mut self, generation: u64) {
        self.dropped_before = generation;
        self.frames.clear();
    }

    pub fn accepts(&self, generation: u64) -> bool {
        generation >= self.dropped_before
    }

    // a result from before a seek is dropped, one from before a scale change is kept
    pub fn store(
        &mut self,
        generation: u64,
        frame_index: u64,
        reduce: u8,
        frame: CachedFrame,
    ) -> bool {
        if !self.accepts(generation) {
            return false;
        }
        // a frame decoded at the old scale must not replace one already made at the new
        if self
            .frames
            .get(&frame_index)
            .is_some_and(|held| held.generation > generation)
        {
            return false;
        }
        let decoded_since = match (&frame, self.frames.get(&frame_index)) {
            (CachedFrame::Failed(_), _) => None,
            (CachedFrame::Decoded(_), Some(held)) => held.decoded_since.or(Some(Instant::now())),
            (CachedFrame::Decoded(_), None) => Some(Instant::now()),
        };
        self.frames.insert(
            frame_index,
            CachedResult {
                frame,
                reduce,
                generation,
                decoded_since,
            },
        );
        true
    }

    pub fn decoded_by(&self, frame_index: u64, deadline: Instant) -> bool {
        self.frames
            .get(&frame_index)
            .and_then(|held| held.decoded_since)
            .is_some_and(|since| since <= deadline)
    }

    pub fn holds_at(&self, frame_index: u64, reduce: u8) -> bool {
        self.frames
            .get(&frame_index)
            .is_some_and(|held| held.reduce == reduce && held.generation >= self.rerendered_from)
    }

    // frames already decoded keep showing until their new results arrive
    pub fn rerender_from(&mut self, generation: u64) {
        self.rerendered_from = generation;
    }

    pub fn decoded(&self, frame_index: u64) -> Option<Arc<RgbaFrame>> {
        match self.frames.get(&frame_index) {
            Some(CachedResult {
                frame: CachedFrame::Decoded(frame),
                ..
            }) => Some(frame.clone()),
            _ => None,
        }
    }

    pub fn decoded_at(&self, frame_index: u64, reduce: u8) -> Option<Arc<RgbaFrame>> {
        match self.frames.get(&frame_index) {
            Some(CachedResult {
                frame: CachedFrame::Decoded(frame),
                reduce: held,
                generation,
                ..
            }) if *held == reduce && *generation >= self.rerendered_from => Some(frame.clone()),
            _ => None,
        }
    }

    pub fn failure(&self, frame_index: u64) -> Option<&str> {
        match self.frames.get(&frame_index) {
            Some(CachedResult {
                frame: CachedFrame::Failed(reason),
                ..
            }) => Some(reason),
            _ => None,
        }
    }

    // what the clock shows when the frame it asked for has not arrived
    pub fn newest_decoded_in(&self, first: u64, last: u64) -> Option<u64> {
        self.frames
            .range(first..=last)
            .rev()
            .find(|(_, held)| matches!(held.frame, CachedFrame::Decoded(_)))
            .map(|(index, _)| *index)
    }

    pub fn forget_before(&mut self, first: u64) {
        self.frames.retain(|index, _| *index >= first);
    }

    // the frames from first on become the frames from 0, and results still in flight are dropped
    pub fn rebase(&mut self, first: u64, generation: u64) {
        self.dropped_before = generation;
        let kept = self.frames.split_off(&first);
        self.frames = kept
            .into_iter()
            .map(|(index, held)| (index - first, held))
            .collect();
    }

    pub fn forget_from(&mut self, first: u64, generation: u64) {
        self.dropped_before = generation;
        self.frames.split_off(&first);
    }

    pub fn len(&self) -> usize {
        self.frames.len()
    }
}

#[cfg(feature = "jpeg2000")]
enum Popped<T> {
    Job(T),
    Timeout,
    Closed,
}

struct JobQueue<T> {
    jobs: Mutex<Option<VecDeque<T>>>,
    ready: Condvar,
}

impl<T> JobQueue<T> {
    fn new() -> Arc<Self> {
        Arc::new(JobQueue {
            jobs: Mutex::new(Some(VecDeque::new())),
            ready: Condvar::new(),
        })
    }

    fn push(&self, job: T) {
        let mut jobs = self.jobs.lock().unwrap();
        if let Some(queue) = jobs.as_mut() {
            queue.push_back(job);
            self.ready.notify_one();
        }
    }

    // a seek must not leave workers finishing frames the cache will refuse
    fn discard_queued(&self) {
        let mut jobs = self.jobs.lock().unwrap();
        if let Some(queue) = jobs.as_mut() {
            queue.clear();
        }
    }

    fn pop(&self) -> Option<T> {
        let mut jobs = self.jobs.lock().unwrap();
        loop {
            let queue = jobs.as_mut()?;
            if let Some(job) = queue.pop_front() {
                return Some(job);
            }
            jobs = self.ready.wait(jobs).unwrap();
        }
    }

    fn close(&self) {
        *self.jobs.lock().unwrap() = None;
        self.ready.notify_all();
    }
}

#[cfg(feature = "jpeg2000")]
impl<T> JobQueue<T> {
    fn pop_timeout(&self, timeout: std::time::Duration) -> Popped<T> {
        let mut jobs = self.jobs.lock().unwrap();
        loop {
            let Some(queue) = jobs.as_mut() else {
                return Popped::Closed;
            };
            if let Some(job) = queue.pop_front() {
                return Popped::Job(job);
            }
            let (guard, waited) = self.ready.wait_timeout(jobs, timeout).unwrap();
            jobs = guard;
            if waited.timed_out() {
                return Popped::Timeout;
            }
        }
    }

    fn push_front(&self, job: T) {
        let mut jobs = self.jobs.lock().unwrap();
        if let Some(queue) = jobs.as_mut() {
            queue.push_front(job);
            self.ready.notify_one();
        }
    }

    fn drain(&self) -> Vec<T> {
        let mut jobs = self.jobs.lock().unwrap();
        jobs.as_mut()
            .map(|queue| queue.drain(..).collect())
            .unwrap_or_default()
    }

    // blocks while the queue is empty and `open` holds, None once either ends
    fn pop_while_open(&self, open: &std::sync::atomic::AtomicBool) -> Option<T> {
        let mut jobs = self.jobs.lock().unwrap();
        loop {
            if !open.load(std::sync::atomic::Ordering::Acquire) {
                return None;
            }
            let queue = jobs.as_mut()?;
            if let Some(job) = queue.pop_front() {
                return Some(job);
            }
            jobs = self.ready.wait(jobs).unwrap();
        }
    }

    fn wake_all(&self) {
        let _jobs = self.jobs.lock().unwrap();
        self.ready.notify_all();
    }

    fn is_closed(&self) -> bool {
        self.jobs.lock().unwrap().is_none()
    }

    fn is_empty(&self) -> bool {
        self.jobs
            .lock()
            .unwrap()
            .as_ref()
            .is_none_or(|queue| queue.is_empty())
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Route {
    Device,
    Cpu,
}

// the device decodes full resolution only, and only while the plugin is switched on
fn route(reduce: u8, device_switched_on: bool) -> Route {
    if reduce == 0 && device_switched_on {
        Route::Device
    } else {
        Route::Cpu
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PlaybackDecoder {
    Device,
    CpuWithGpuSettingOff,
    CpuAtReducedResolution,
    CpuWithNoAcceleratorPlugin,
    CpuAfterTheDeviceStopped,
}

impl PlaybackDecoder {
    fn line(self) -> &'static str {
        match self {
            PlaybackDecoder::Device => "grok player: decoding on the device",
            PlaybackDecoder::CpuWithGpuSettingOff => {
                "grok player: decoding on the cpu, gpu setting off"
            }
            PlaybackDecoder::CpuAtReducedResolution => {
                "grok player: decoding on the cpu, reduced resolution"
            }
            PlaybackDecoder::CpuWithNoAcceleratorPlugin => {
                "grok player: decoding on the cpu, no accelerator plugin"
            }
            PlaybackDecoder::CpuAfterTheDeviceStopped => {
                "grok player: decoding on the cpu, the device stopped returning frames"
            }
        }
    }
}

// a full resolution frame with the setting on reaches the cpu only when there is no device queue
fn cpu_decoder(reduce: u8, device_switched_on: bool) -> PlaybackDecoder {
    if !device_switched_on {
        PlaybackDecoder::CpuWithGpuSettingOff
    } else if reduce > 0 {
        PlaybackDecoder::CpuAtReducedResolution
    } else {
        PlaybackDecoder::CpuWithNoAcceleratorPlugin
    }
}

pub(super) struct DecodePool {
    cpu_queue: Arc<JobQueue<DecodeJob>>,
    device_queue: Option<Arc<JobQueue<DecodeJob>>>,
    workers: Vec<JoinHandle<()>>,
    device_thread: Option<JoinHandle<()>>,
    device_stopped: Arc<AtomicBool>,
    cache: Arc<Mutex<FrameCache>>,
    capacity: Arc<Mutex<DecodeCapacity>>,
    last_logged_decoder: Mutex<Option<PlaybackDecoder>>,
    pub worker_count: usize,
}

impl DecodePool {
    pub fn start(finished: Sender<Command>) -> Self {
        let worker_count = std::thread::available_parallelism()
            .map(|count| count.get())
            .unwrap_or(FALLBACK_WORKER_COUNT);
        let cpu_queue = JobQueue::new();
        let cache = Arc::new(Mutex::new(FrameCache::new()));
        let capacity = Arc::new(Mutex::new(DecodeCapacity::new(worker_count)));
        let workers = (0..worker_count)
            .map(|_| {
                let queue = cpu_queue.clone();
                let cache = cache.clone();
                let capacity = capacity.clone();
                let finished = finished.clone();
                std::thread::spawn(move || run_worker(&queue, &cache, &capacity, &finished))
            })
            .collect();
        let device_stopped = Arc::new(AtomicBool::new(false));
        #[cfg(not(feature = "jpeg2000"))]
        let (device_queue, device_thread) = (None, None);
        #[cfg(feature = "jpeg2000")]
        let (device_queue, device_thread) =
            device::start(&cpu_queue, &cache, &capacity, &finished, &device_stopped);
        DecodePool {
            cpu_queue,
            device_queue,
            workers,
            device_thread,
            device_stopped,
            cache,
            capacity,
            last_logged_decoder: Mutex::new(None),
            worker_count,
        }
    }

    pub fn lookahead_frames(&self) -> usize {
        self.worker_count * LOOKAHEAD_FRAMES_PER_WORKER
    }

    pub fn submit(&self, job: DecodeJob) {
        let device_switched_on = crate::grok_encoder::gpu_active();
        if device_switched_on && self.device_stopped.load(Ordering::Acquire) {
            self.log_decoder(PlaybackDecoder::CpuAfterTheDeviceStopped);
            self.cpu_queue.push(job);
            return;
        }
        match (&self.device_queue, route(job.reduce, device_switched_on)) {
            (Some(device_queue), Route::Device) => {
                self.log_decoder(PlaybackDecoder::Device);
                device_queue.push(job);
            }
            _ => {
                self.log_decoder(cpu_decoder(job.reduce, device_switched_on));
                self.cpu_queue.push(job);
            }
        }
    }

    fn log_decoder(&self, decoder: PlaybackDecoder) {
        let mut last = self.last_logged_decoder.lock().unwrap();
        if *last == Some(decoder) {
            return;
        }
        *last = Some(decoder);
        eprintln!("{}", decoder.line());
    }

    pub fn restart(&self, generation: u64) {
        self.discard_queued_jobs();
        self.cache.lock().unwrap().restart(generation);
    }

    // a scale change resubmits what had not started and keeps every decoded frame
    pub fn discard_queued_jobs(&self) {
        self.cpu_queue.discard_queued();
        if let Some(device_queue) = &self.device_queue {
            device_queue.discard_queued();
        }
    }

    pub fn decode_capacity_fps(&self) -> Option<f64> {
        self.capacity.lock().unwrap().frames_per_second()
    }

    pub fn measure_capacity_from(&self, generation: u64) {
        self.capacity.lock().unwrap().restart(generation);
    }

    pub fn rerender_from(&self, generation: u64) {
        self.cache.lock().unwrap().rerender_from(generation);
    }

    pub fn record_failure(&self, generation: u64, frame_index: u64, reduce: u8, reason: String) {
        self.cache.lock().unwrap().store(
            generation,
            frame_index,
            reduce,
            CachedFrame::Failed(reason),
        );
    }

    pub fn holds_at(&self, frame_index: u64, reduce: u8) -> bool {
        self.cache.lock().unwrap().holds_at(frame_index, reduce)
    }

    pub fn decoded(&self, frame_index: u64) -> Option<Arc<RgbaFrame>> {
        self.cache.lock().unwrap().decoded(frame_index)
    }

    pub fn decoded_at(&self, frame_index: u64, reduce: u8) -> Option<Arc<RgbaFrame>> {
        self.cache.lock().unwrap().decoded_at(frame_index, reduce)
    }

    pub fn failure(&self, frame_index: u64) -> Option<String> {
        self.cache
            .lock()
            .unwrap()
            .failure(frame_index)
            .map(str::to_string)
    }

    pub fn newest_decoded_in(&self, first: u64, last: u64) -> Option<u64> {
        self.cache.lock().unwrap().newest_decoded_in(first, last)
    }

    pub fn decoded_by(&self, frame_index: u64, deadline: Instant) -> bool {
        self.cache.lock().unwrap().decoded_by(frame_index, deadline)
    }

    pub fn forget_before(&self, first: u64) {
        self.cache.lock().unwrap().forget_before(first);
    }

    pub fn rebase(&self, first: u64, generation: u64) {
        self.discard_queued_jobs();
        self.cache.lock().unwrap().rebase(first, generation);
    }

    pub fn forget_from(&self, first: u64, generation: u64) {
        self.discard_queued_jobs();
        self.cache.lock().unwrap().forget_from(first, generation);
    }

    pub fn cached_frame_count(&self) -> usize {
        self.cache.lock().unwrap().len()
    }
}

impl Drop for DecodePool {
    fn drop(&mut self) {
        // the device thread ends its batch first, its last frames land on the cpu queue
        if let Some(device_queue) = &self.device_queue {
            device_queue.close();
        }
        if let Some(device_thread) = self.device_thread.take() {
            let _ = device_thread.join();
        }
        self.cpu_queue.close();
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

fn run_worker(
    queue: &JobQueue<DecodeJob>,
    cache: &Mutex<FrameCache>,
    capacity: &Mutex<DecodeCapacity>,
    finished: &Sender<Command>,
) {
    while let Some(job) = queue.pop() {
        if !cache.lock().unwrap().accepts(job.generation) {
            continue;
        }
        let reduce = job.reduce;
        let started = Instant::now();
        let rendered = decode_job(
            job.codestream,
            reduce,
            job.render,
            &job.mxf,
            &job.display,
            job.deep_colour,
        );
        capacity.lock().unwrap().record_cpu(
            job.generation,
            started.elapsed().as_secs_f64(),
            jobs_per_frame(job.stereo.as_ref()),
        );
        let Some(decoded) = cached_frame(job.stereo.as_ref(), rendered) else {
            continue;
        };
        cache
            .lock()
            .unwrap()
            .store(job.generation, job.frame_index, reduce, decoded);
        if finished.send(Command::DecodeFinished).is_err() {
            return;
        }
    }
}

pub(super) fn jobs_per_frame(stereo: Option<&StereoHalf>) -> usize {
    if stereo.is_some() { 2 } else { 1 }
}

// one eye waits for the other, None until both are in
fn cached_frame(
    stereo: Option<&StereoHalf>,
    rendered: Result<RgbaFrame, String>,
) -> Option<CachedFrame> {
    let rendered = match stereo {
        Some(half) => half.pair.complete(half.eye, rendered)?,
        None => rendered,
    };
    Some(match rendered {
        Ok(frame) => CachedFrame::Decoded(Arc::new(frame)),
        Err(reason) => CachedFrame::Failed(reason),
    })
}

fn decode_job(
    codestream: Vec<u8>,
    reduce: u8,
    render: DisplayRender,
    mxf: &std::path::Path,
    display: &Display,
    deep_colour: bool,
) -> Result<RgbaFrame, String> {
    let decoded = crate::grok_decoder::decode_on_cpu(codestream, reduce, SINGLE_DECODE_THREAD)?;
    render_decoded(&decoded, render, mxf, display, deep_colour)
}

fn render_decoded(
    decoded: &DecodedFrame,
    render: DisplayRender,
    mxf: &std::path::Path,
    display: &Display,
    deep_colour: bool,
) -> Result<RgbaFrame, String> {
    let render = match render {
        DisplayRender::DcpXyz if deep_colour => return dcp_rgba16(decoded, display),
        DisplayRender::DcpXyz => FrameRender::Dcp(display),
        DisplayRender::Imf(ref colour) => FrameRender::Imf(colour),
        DisplayRender::PlainRgb => {
            return plain_rgb8(decoded, mxf).map(|frame| RgbaFrame::from_rgb8(&frame));
        }
    };
    preview::display_frame_from_decoded(decoded, render, mxf)
        .map(|frame| RgbaFrame::from_rgb8(&frame))
        .map_err(|e| e.to_string())
}

fn dcp_rgba16(decoded: &DecodedFrame, display: &Display) -> Result<RgbaFrame, String> {
    let raw = decoded.to_xyz12le()?;
    let mut rgb = Vec::new();
    display.apply16(&raw, &mut rgb);
    Ok(RgbaFrame::from_rgb16(decoded.width, decoded.height, &rgb))
}

fn plain_rgb8(decoded: &DecodedFrame, mxf: &std::path::Path) -> Result<Rgb8Frame, String> {
    if decoded.components.len() != RGB_COMPONENT_COUNT {
        return Err(format!(
            "{} decodes to {} components, and a codestream with no colour signalling is shown \
             only as {RGB_COMPONENT_COUNT}-component RGB",
            mxf.display(),
            decoded.components.len()
        ));
    }
    let samples = decoded.width as usize * decoded.height as usize;
    let mut data = Vec::with_capacity(samples * RGB_COMPONENT_COUNT);
    for sample in 0..samples {
        for component in &decoded.components {
            data.push(to_eight_bits(component[sample], decoded.precision));
        }
    }
    Ok(Rgb8Frame {
        width: decoded.width,
        height: decoded.height,
        data,
    })
}

fn to_eight_bits(code: i32, precision: u8) -> u8 {
    let full_scale = u8::MAX as i32;
    let code = code.max(0);
    if precision >= DISPLAY_PRECISION_BITS {
        return (code >> (precision - DISPLAY_PRECISION_BITS)).min(full_scale) as u8;
    }
    // a shift would leave the brightest sample short of white
    let maximum = ((1i32 << precision) - 1).max(1);
    (code.min(maximum) * full_scale / maximum) as u8
}

// the plugin's in-memory decode batch: its workers pull frames from the device queue,
// its threads hand decoded planes back, one backend thread begins and ends the batch
#[cfg(feature = "jpeg2000")]
mod device {
    use super::super::stereo::EyeArrangement;
    use super::super::{OPAQUE_ALPHA, RGBA_SAMPLES_PER_PIXEL, RgbaSamples};
    #[cfg(feature = "excalibur")]
    use super::excalibur_batch::Batch;
    #[cfg(feature = "grok-ffi")]
    use super::grok_batch::Batch;
    use super::*;
    use crate::device_lease::{DEVICE_LEASE, PlaybackLease};
    use crate::preview_colour::DisplayTransform;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Duration;

    // how often the backend looks for an encode waiting on the device or a stalled tail
    const POLL: Duration = Duration::from_millis(100);
    // polls with frames inside the pipeline, nothing queued and no frame back before the
    // batch is drained: the pipeline holds a cluster of finished frames behind an empty pull
    const IDLE_POLLS_BEFORE_DRAIN: u32 = 5;
    // polls with frames queued and none back before the device counts as stopped
    const IDLE_POLLS_BEFORE_THE_DEVICE_STOPPED: u32 = 20;

    #[derive(Debug, PartialEq, Eq)]
    pub(super) enum PipelineWait {
        Working,
        TailHeldBack,
        DeviceStopped,
    }

    pub(super) fn pipeline_wait(
        polls_without_a_frame_back: u32,
        queue_empty: bool,
    ) -> PipelineWait {
        if queue_empty && polls_without_a_frame_back >= IDLE_POLLS_BEFORE_DRAIN {
            PipelineWait::TailHeldBack
        } else if !queue_empty && polls_without_a_frame_back >= IDLE_POLLS_BEFORE_THE_DEVICE_STOPPED
        {
            PipelineWait::DeviceStopped
        } else {
            PipelineWait::Working
        }
    }

    pub(super) fn start(
        cpu_queue: &Arc<JobQueue<DecodeJob>>,
        cache: &Arc<Mutex<FrameCache>>,
        capacity: &Arc<Mutex<DecodeCapacity>>,
        finished: &Sender<Command>,
        device_stopped: &Arc<AtomicBool>,
    ) -> (Option<Arc<JobQueue<DecodeJob>>>, Option<JoinHandle<()>>) {
        let queue = JobQueue::new();
        let backend = Backend {
            state: Arc::new(CallbackState {
                queue: queue.clone(),
                cpu_queue: cpu_queue.clone(),
                cache: cache.clone(),
                capacity: capacity.clone(),
                finished: finished.clone(),
                pull_open: AtomicBool::new(false),
                batch_render: Mutex::new(None),
                batch_device_colour: Mutex::new(DeviceColour::Cpu),
                batch_picture_size: Mutex::new(None),
                in_flight: AtomicUsize::new(0),
                returned: AtomicUsize::new(0),
            }),
            batch: None,
            device_stopped: device_stopped.clone(),
            declined_generation: None,
            last_fallback: None,
            idle_polls: 0,
            returned_at_last_poll: 0,
        };
        let thread = std::thread::spawn(move || backend.run());
        (Some(queue), Some(thread))
    }

    // what the plugin's pull and frame callbacks need, one per pool
    pub(super) struct CallbackState {
        queue: Arc<JobQueue<DecodeJob>>,
        cpu_queue: Arc<JobQueue<DecodeJob>>,
        cache: Arc<Mutex<FrameCache>>,
        capacity: Arc<Mutex<DecodeCapacity>>,
        finished: Sender<Command>,
        // false makes every pull return false, which ends the plugin's workers
        pull_open: AtomicBool,
        // the render the running batch began with
        batch_render: Mutex<Option<DisplayRender>>,
        // what the running batch asked the device to colour DCP frames with
        batch_device_colour: Mutex<DeviceColour>,
        batch_picture_size: Mutex<Option<(u32, u32)>>,
        in_flight: AtomicUsize,
        returned: AtomicUsize,
    }

    // travels through the plugin as the frame's user pointer and owns the bytes it reads
    pub(super) struct FrameContext {
        generation: u64,
        frame_index: u64,
        reduce: u8,
        render: DisplayRender,
        mxf: PathBuf,
        pub codestream: Vec<u8>,
        display: Arc<Display>,
        stereo: Option<StereoHalf>,
        deep_colour: bool,
    }

    pub(super) enum DevicePicture {
        // the codestream's own samples, coloured on the calling thread
        Planes(DecodedFrame),
        Coloured(RgbaFrame),
    }

    #[derive(Clone, Copy)]
    pub(super) struct DisplayTables<'a> {
        pub transfer: &'a [f32],
        pub matrix: Option<&'a [f32; 9]>,
        pub output_thresholds: Option<&'a [f32]>,
    }

    #[derive(Clone, Copy)]
    pub(super) enum BatchColour<'a> {
        Codestream,
        BuiltInSrgb,
        Tables(DisplayTables<'a>),
    }

    struct RunningBatch {
        batch: Batch,
        _lease: PlaybackLease<'static>,
    }

    struct Backend {
        state: Arc<CallbackState>,
        batch: Option<RunningBatch>,
        device_stopped: Arc<AtomicBool>,
        // the plugin declined this generation's shape, its frames stay on the cpu
        declined_generation: Option<u64>,
        last_fallback: Option<CpuFallback>,
        idle_polls: u32,
        returned_at_last_poll: usize,
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum CpuFallback {
        EncodeHoldsTheDevice,
        DeviceDeclinedTheBatch,
        DeviceStopped,
    }

    impl CpuFallback {
        fn line(self) -> &'static str {
            match self {
                CpuFallback::EncodeHoldsTheDevice => {
                    "grok player: frames to the cpu, an encode holds the device"
                }
                CpuFallback::DeviceDeclinedTheBatch => {
                    "grok player: frames to the cpu, the device declined the batch"
                }
                CpuFallback::DeviceStopped => {
                    "grok player: frames to the cpu, the device stopped returning frames"
                }
            }
        }
    }

    impl Backend {
        fn run(mut self) {
            loop {
                // while a batch runs the queue belongs to the plugin's pulls
                if self.batch.is_some() {
                    std::thread::sleep(POLL);
                    if self.state.queue.is_closed() {
                        break;
                    }
                    self.poll();
                    continue;
                }
                match self.state.queue.pop_timeout(POLL) {
                    Popped::Closed => break,
                    Popped::Timeout => {}
                    Popped::Job(job) => self.handle(job),
                }
            }
            self.end_batch();
        }

        // give the device to a waiting encode, or drain a stalled tail
        fn poll(&mut self) {
            if DEVICE_LEASE.encode_wants_the_device() {
                self.end_batch();
                return;
            }
            // a pull closed it for a frame the running batch cannot colour or has no room for
            if !self.state.pull_open.load(Ordering::Acquire) {
                self.end_batch();
                return;
            }
            let in_flight = self.state.in_flight.load(Ordering::Acquire);
            let returned = self.state.returned.load(Ordering::Acquire);
            let waiting = in_flight > 0 && returned == self.returned_at_last_poll;
            self.returned_at_last_poll = returned;
            self.idle_polls = if waiting { self.idle_polls + 1 } else { 0 };
            match pipeline_wait(self.idle_polls, self.state.queue.is_empty()) {
                PipelineWait::Working => {}
                PipelineWait::TailHeldBack => self.end_batch(),
                PipelineWait::DeviceStopped => {
                    self.device_stopped.store(true, Ordering::Release);
                    self.move_queued_jobs_to_cpu(CpuFallback::DeviceStopped);
                    self.end_batch();
                }
            }
        }

        // the first job of a batch is its shape; the plugin's workers pull it back out
        fn handle(&mut self, job: DecodeJob) {
            self.idle_polls = 0;
            if self.device_stopped.load(Ordering::Acquire) {
                self.queue_on_cpu(job, CpuFallback::DeviceStopped);
                return;
            }
            if DEVICE_LEASE.encode_wants_the_device() {
                self.end_batch();
                self.queue_on_cpu(job, CpuFallback::EncodeHoldsTheDevice);
                return;
            }
            if self.declined_generation == Some(job.generation) {
                self.queue_on_cpu(job, CpuFallback::DeviceDeclinedTheBatch);
                return;
            }
            self.begin_batch(job);
        }

        fn queue_on_cpu(&mut self, job: DecodeJob, fallback: CpuFallback) {
            if self.last_fallback != Some(fallback) {
                self.last_fallback = Some(fallback);
                eprintln!("{}", fallback.line());
            }
            self.state.cpu_queue.push(job);
        }

        fn begin_batch(&mut self, shape: DecodeJob) {
            let Some(lease) = DEVICE_LEASE.try_acquire_for_playback() else {
                self.queue_on_cpu(shape, CpuFallback::EncodeHoldsTheDevice);
                return;
            };
            self.state.pull_open.store(true, Ordering::Release);
            // an App 2E batch hands the device the transform the host would run
            let app2e = match shape.render {
                DisplayRender::Imf(ref colour) => Some(DisplayTransform::new(colour)),
                DisplayRender::DcpXyz | DisplayRender::PlainRgb => None,
            };
            let gamut_matrix = app2e
                .as_ref()
                .and_then(|transform| transform.matrix)
                .map(row_major);
            let device_colour = device_colour(&shape);
            let app2e_tables = app2e.as_ref().map(|transform| DisplayTables {
                transfer: &transform.transfer,
                matrix: gamut_matrix.as_ref(),
                output_thresholds: None,
            });
            #[cfg(all(feature = "icc", device_output_thresholds))]
            let profile_tables = device_colour.profile_tables();
            #[cfg(all(feature = "icc", device_output_thresholds))]
            let display_tables =
                app2e_tables.or(profile_tables.as_ref().map(|tables| DisplayTables {
                    transfer: &tables.transfer,
                    matrix: Some(&tables.matrix),
                    output_thresholds: Some(&tables.output_thresholds),
                }));
            #[cfg(not(all(feature = "icc", device_output_thresholds)))]
            let display_tables = app2e_tables;
            let colour = match display_tables {
                Some(tables) => BatchColour::Tables(tables),
                None if matches!(device_colour, DeviceColour::BuiltInSrgb) => {
                    BatchColour::BuiltInSrgb
                }
                None => BatchColour::Codestream,
            };
            // the plugin's workers pull inside begin, so the render is on record first
            *self.state.batch_render.lock().unwrap() = Some(shape.render);
            *self.state.batch_device_colour.lock().unwrap() = device_colour;
            *self.state.batch_picture_size.lock().unwrap() = picture_size(&shape.codestream);
            let codestream = shape.codestream.clone();
            let generation = shape.generation;
            self.state.queue.push_front(shape);
            let begun = Batch::begin(&self.state, &codestream, colour);
            let batch = match begun {
                Ok(Some(batch)) => batch,
                declined => {
                    self.state.pull_open.store(false, Ordering::Release);
                    *self.state.batch_render.lock().unwrap() = None;
                    if let Err(e) = declined {
                        tracing::warn!("the GPU plugin failed to start a decode batch: {e}");
                    }
                    self.declined_generation = Some(generation);
                    return;
                }
            };
            eprintln!(
                "grok player: device batch open, colour on the {}",
                if batch.rgb8_on_device() {
                    "device"
                } else {
                    "cpu"
                }
            );
            self.batch = Some(RunningBatch {
                batch,
                _lease: lease,
            });
            self.last_fallback = None;
            self.returned_at_last_poll = self.state.returned.load(Ordering::Acquire);
            self.idle_polls = 0;
        }

        // every pulled frame has reached the frame callback when this returns; jobs
        // still queued wait for the next batch or go to the cpu when an encode holds it
        fn end_batch(&mut self) {
            let Some(RunningBatch { batch, _lease }) = self.batch.take() else {
                return;
            };
            self.state.pull_open.store(false, Ordering::Release);
            *self.state.batch_render.lock().unwrap() = None;
            self.state.queue.wake_all();
            // the plugin hands back the frames of a device that stopped, then returns false
            if let Err(e) = batch.end() {
                tracing::warn!("the GPU plugin's decode batch: {e}");
                self.device_stopped.store(true, Ordering::Release);
            }
            eprintln!("grok player: device batch closed");
            let fallback = if self.device_stopped.load(Ordering::Acquire) {
                CpuFallback::DeviceStopped
            } else if DEVICE_LEASE.encode_wants_the_device() {
                CpuFallback::EncodeHoldsTheDevice
            } else {
                return;
            };
            self.move_queued_jobs_to_cpu(fallback);
        }

        fn move_queued_jobs_to_cpu(&mut self, fallback: CpuFallback) {
            for job in self.state.queue.drain() {
                self.queue_on_cpu(job, fallback);
            }
        }
    }

    fn row_major(matrix: [[f32; 3]; 3]) -> [f32; 9] {
        let [first, second, third] = matrix;
        [
            first[0], first[1], first[2], second[0], second[1], second[2], third[0], third[1],
            third[2],
        ]
    }

    impl FrameContext {
        fn into_job(self) -> DecodeJob {
            DecodeJob {
                generation: self.generation,
                frame_index: self.frame_index,
                codestream: self.codestream,
                reduce: self.reduce,
                render: self.render,
                mxf: self.mxf,
                display: self.display,
                stereo: self.stereo,
                deep_colour: self.deep_colour,
            }
        }
    }

    fn picture_size(codestream: &[u8]) -> Option<(u32, u32)> {
        crate::j2k::parse_j2k_header(codestream).map(|header| (header.width, header.height))
    }

    // what colours a DCP frame on the device, every other frame keeps its own path
    pub(super) enum DeviceColour {
        Cpu,
        BuiltInSrgb,
        // a monitor profile's matrix and output curves, which grok without output thresholds cannot take
        #[cfg(all(feature = "icc", device_output_thresholds))]
        Profile(Arc<Display>),
    }

    impl DeviceColour {
        fn same_as(&self, other: &DeviceColour) -> bool {
            match (self, other) {
                (DeviceColour::Cpu, DeviceColour::Cpu) => true,
                (DeviceColour::BuiltInSrgb, DeviceColour::BuiltInSrgb) => true,
                #[cfg(all(feature = "icc", device_output_thresholds))]
                (DeviceColour::Profile(this), DeviceColour::Profile(that)) => {
                    Arc::ptr_eq(this, that)
                }
                _ => false,
            }
        }

        #[cfg(all(feature = "icc", device_output_thresholds))]
        fn profile_tables(&self) -> Option<crate::colour::DeviceDisplayTables> {
            let DeviceColour::Profile(display) = self else {
                return None;
            };
            match &**display {
                Display::Icc(transform) => Some(transform.device_tables()),
                Display::Srgb(_) => None,
            }
        }
    }

    pub(super) fn device_colour(job: &DecodeJob) -> DeviceColour {
        if !matches!(job.render, DisplayRender::DcpXyz) {
            return DeviceColour::Cpu;
        }
        match &*job.display {
            Display::Srgb(_) => DeviceColour::BuiltInSrgb,
            #[cfg(all(feature = "icc", device_output_thresholds))]
            Display::Icc(_) => DeviceColour::Profile(job.display.clone()),
            #[cfg(all(feature = "icc", not(device_output_thresholds)))]
            Display::Icc(_) => DeviceColour::Cpu,
        }
    }

    impl CallbackState {
        // runs on the plugin's worker threads, several at once, blocking while the queue is empty
        pub(super) fn next_frame(&self) -> Option<FrameContext> {
            let job = loop {
                let job = self.queue.pop_while_open(&self.pull_open)?;
                // the batch holds one render's transform
                let batch_render = *self.batch_render.lock().unwrap();
                if batch_render.is_some_and(|render| render != job.render) {
                    self.cpu_queue.push(job);
                    continue;
                }
                let same_colour =
                    device_colour(&job).same_as(&self.batch_device_colour.lock().unwrap());
                let same_size =
                    picture_size(&job.codestream) == *self.batch_picture_size.lock().unwrap();
                if !same_colour || !same_size {
                    // the backend ends this batch and begins one for the new display transform or size
                    self.pull_open.store(false, Ordering::Release);
                    self.queue.push_front(job);
                    return None;
                }
                break job;
            };
            self.in_flight.fetch_add(1, Ordering::AcqRel);
            Some(FrameContext {
                generation: job.generation,
                frame_index: job.frame_index,
                reduce: job.reduce,
                render: job.render,
                mxf: job.mxf,
                codestream: job.codestream,
                display: job.display,
                stereo: job.stereo,
                deep_colour: job.deep_colour,
            })
        }

        // runs on the plugin's threads, concurrently with itself, None for a frame the device refused
        pub(super) fn finish_frame(
            &self,
            context: FrameContext,
            picture: Option<Result<DevicePicture, String>>,
        ) {
            match picture {
                None => self.cpu_queue.push(context.into_job()),
                Some(picture) => {
                    // colour runs here, on the plugin's thread: a queued copy of the planes is
                    // 84 MB a 4K frame and the pipeline runs ahead of the colour workers
                    let rendered = picture.and_then(|picture| match picture {
                        DevicePicture::Coloured(frame) => Ok(frame),
                        DevicePicture::Planes(decoded) => render_decoded(
                            &decoded,
                            context.render,
                            &context.mxf,
                            &context.display,
                            context.deep_colour,
                        ),
                    });
                    if rendered.is_ok() {
                        crate::grok_encoder::count_batch_accelerated_frame();
                    }
                    // the plugin holds its last frames back while no pull has more for it
                    let more_work = !self.queue.is_empty();
                    self.capacity.lock().unwrap().record_device_return(
                        context.generation,
                        Instant::now(),
                        jobs_per_frame(context.stereo.as_ref()),
                        more_work,
                    );
                    if let Some(cached) = cached_frame(context.stereo.as_ref(), rendered) {
                        self.cache.lock().unwrap().store(
                            context.generation,
                            context.frame_index,
                            context.reduce,
                            cached,
                        );
                        let _ = self.finished.send(Command::DecodeFinished);
                    }
                }
            }
            self.in_flight.fetch_sub(1, Ordering::AcqRel);
            self.returned.fetch_add(1, Ordering::AcqRel);
        }
    }

    pub(super) fn opaque_rgba(data: &[u8], width: u32, height: u32, stride: usize) -> RgbaFrame {
        let row_bytes = width as usize * RGB_COMPONENT_COUNT;
        let mut rgba =
            Vec::with_capacity(width as usize * height as usize * RGBA_SAMPLES_PER_PIXEL);
        for row in data.chunks(stride).take(height as usize) {
            for colour in row[..row_bytes].as_chunks::<RGB_COMPONENT_COUNT>().0 {
                rgba.extend_from_slice(colour);
                rgba.push(OPAQUE_ALPHA);
            }
        }
        RgbaFrame {
            width,
            height,
            samples: RgbaSamples::Eight(rgba),
            eyes: EyeArrangement::Single,
        }
    }
}

#[cfg(feature = "excalibur")]
mod excalibur_batch {
    use super::device::{BatchColour, CallbackState, DevicePicture, FrameContext, opaque_rgba};
    use super::*;
    use excalibur::gpu::{DecodeBatch, DecodeColour, DecodeQueue, Picture};

    pub(super) struct Batch(DecodeBatch);

    impl Batch {
        pub fn begin(
            state: &Arc<CallbackState>,
            codestream: &[u8],
            colour: BatchColour,
        ) -> Result<Option<Self>, String> {
            let Some(device) = crate::grok_encoder::active_device() else {
                return Ok(None);
            };
            let colour = match colour {
                BatchColour::Codestream => DecodeColour::Codestream,
                BatchColour::BuiltInSrgb => DecodeColour::Srgb,
                BatchColour::Tables(tables) => DecodeColour::Display {
                    transfer: tables.transfer,
                    matrix: tables.matrix,
                    output_thresholds: tables.output_thresholds,
                },
            };
            let batch = device
                .begin_decode(codestream, colour, PlayerQueue(state.clone()))
                .map_err(|e| e.to_string())?;
            Ok(batch.map(Batch))
        }

        pub fn rgb8_on_device(&self) -> bool {
            self.0.rgb8_on_device()
        }

        pub fn end(self) -> Result<(), String> {
            self.0.end().map_err(|e| e.to_string())
        }
    }

    impl AsRef<[u8]> for FrameContext {
        fn as_ref(&self) -> &[u8] {
            &self.codestream
        }
    }

    struct PlayerQueue(Arc<CallbackState>);

    impl DecodeQueue for PlayerQueue {
        type Frame = FrameContext;

        fn next(&self) -> Option<FrameContext> {
            self.0.next_frame()
        }

        fn finished(&self, frame: FrameContext, picture: Option<Picture>) {
            let picture = picture.map(|picture| Ok(device_picture(picture)));
            self.0.finish_frame(frame, picture);
        }
    }

    fn device_picture(picture: Picture) -> DevicePicture {
        // the samples are the plugin's until the frame is finished, so they are copied here
        match picture {
            Picture::Rgb8 {
                width,
                height,
                data,
                stride,
            } => DevicePicture::Coloured(opaque_rgba(data, width, height, stride)),
            Picture::Planes {
                width,
                height,
                precision,
                planes,
                stride,
            } => DevicePicture::Planes(DecodedFrame {
                width,
                height,
                precision,
                components: planes
                    .iter()
                    .map(|plane| {
                        plane
                            .chunks(stride)
                            .flat_map(|row| &row[..width as usize])
                            .copied()
                            .collect()
                    })
                    .collect(),
                chroma_subsampled: false,
            }),
        }
    }
}

#[cfg(feature = "grok-ffi")]
mod grok_batch {
    use super::device::{
        BatchColour, CallbackState, DevicePicture, DisplayTables, FrameContext, opaque_rgba,
    };
    use super::*;
    use std::ffi::c_void;

    pub(super) struct Batch {
        rgb8_on_device: bool,
        // the plugin's callbacks read this until the batch ends
        _state: Arc<CallbackState>,
    }

    impl Batch {
        pub fn begin(
            state: &Arc<CallbackState>,
            codestream: &[u8],
            colour: BatchColour,
        ) -> Result<Option<Self>, String> {
            let display_transform = match colour {
                BatchColour::Tables(tables) => Some(device_display_transform(tables)),
                BatchColour::Codestream | BatchColour::BuiltInSrgb => None,
            };
            let mut rgb8_on_device = false;
            let info = grokj2k_sys::grk_plugin_batch_decompress_memory_info {
                codestream: codestream.as_ptr(),
                codestream_length: codestream.len(),
                pull: Some(pull_frame),
                callback: Some(frame_callback),
                user: Arc::as_ptr(state) as *mut c_void,
                srgb8_output: matches!(colour, BatchColour::BuiltInSrgb),
                display_transform: display_transform
                    .as_ref()
                    .map_or(std::ptr::null(), |transform| transform as *const _),
                rgb8_on_device: &mut rgb8_on_device,
            };
            match unsafe { grokj2k_sys::grk_plugin_batch_decompress_memory_begin(info) } {
                0 => Ok(Some(Batch {
                    rgb8_on_device,
                    _state: state.clone(),
                })),
                1 => Ok(None),
                code => Err(format!(
                    "grk_plugin_batch_decompress_memory_begin returned {code}"
                )),
            }
        }

        pub fn rgb8_on_device(&self) -> bool {
            self.rgb8_on_device
        }

        pub fn end(self) -> Result<(), String> {
            if unsafe { grokj2k_sys::grk_plugin_batch_decompress_memory_end() } {
                Ok(())
            } else {
                Err("the device stopped returning frames".to_string())
            }
        }
    }

    // zeroed so fields newer grok headers add stay null
    fn device_display_transform(
        tables: DisplayTables,
    ) -> grokj2k_sys::grk_plugin_display_transform {
        let mut device_transform: grokj2k_sys::grk_plugin_display_transform =
            unsafe { std::mem::zeroed() };
        device_transform.transfer = tables.transfer.as_ptr();
        device_transform.matrix = tables
            .matrix
            .map_or(std::ptr::null(), |matrix| matrix.as_ptr());
        #[cfg(device_output_thresholds)]
        {
            device_transform.output_thresholds = tables
                .output_thresholds
                .map_or(std::ptr::null(), |thresholds| thresholds.as_ptr());
        }
        #[cfg(not(device_output_thresholds))]
        let _ = tables.output_thresholds;
        device_transform
    }

    unsafe extern "C" fn pull_frame(
        user: *mut c_void,
        codestream: *mut *const u8,
        length: *mut usize,
        frame_user: *mut *mut c_void,
    ) -> bool {
        let state = unsafe { &*(user as *const CallbackState) };
        let Some(context) = state.next_frame() else {
            return false;
        };
        let context = Box::new(context);
        unsafe {
            *codestream = context.codestream.as_ptr();
            *length = context.codestream.len();
            *frame_user = Box::into_raw(context) as *mut c_void;
        }
        true
    }

    unsafe extern "C" fn frame_callback(
        user: *mut c_void,
        frame: *mut c_void,
        image: *const grokj2k_sys::grk_image,
    ) {
        let state = unsafe { &*(user as *const CallbackState) };
        let context = unsafe { Box::from_raw(frame as *mut FrameContext) };
        let picture = unsafe { image.as_ref() }.map(|image| {
            if packs_rgb8(image) {
                read_device_rgba8(image).map(DevicePicture::Coloured)
            } else {
                read_device_image(image).map(DevicePicture::Planes)
            }
        });
        state.finish_frame(*context, picture);
    }

    fn packs_rgb8(image: &grokj2k_sys::grk_image) -> bool {
        // a frame of packed 8 bit RGB has its whole buffer in the first component
        image.numcomps as usize == RGB_COMPONENT_COUNT
            && !image.comps.is_null()
            && unsafe { (*image.comps.add(1)).data.is_null() }
    }

    // the device's interleaved 8 bit RGB frame: comps[0] carries the whole buffer
    fn read_device_rgba8(image: &grokj2k_sys::grk_image) -> Result<RgbaFrame, String> {
        if image.comps.is_null() || image.numcomps < RGB_COMPONENT_COUNT as u16 {
            return Err(
                "the device returned an 8 bit RGB frame without three components".to_string(),
            );
        }
        let first = unsafe { &*image.comps };
        if first.data.is_null() || first.prec != DISPLAY_PRECISION_BITS {
            return Err(format!(
                "the device returned an 8 bit RGB frame at {} bits without a buffer",
                first.prec
            ));
        }
        let (width, height) = (first.w as usize, first.h as usize);
        let row_bytes = width * RGB_COMPONENT_COUNT;
        let stride = if first.stride == 0 {
            row_bytes
        } else {
            first.stride as usize
        };
        let bytes = stride * height.saturating_sub(1) + row_bytes;
        let data = unsafe { std::slice::from_raw_parts(first.data as *const u8, bytes) };
        Ok(opaque_rgba(data, first.w, first.h, stride))
    }

    // the planes are the plugin's until the callback returns, so they are copied here
    fn read_device_image(image: &grokj2k_sys::grk_image) -> Result<DecodedFrame, String> {
        let count = image.numcomps as usize;
        if image.comps.is_null() || count == 0 {
            return Err("the device returned a frame with no components".to_string());
        }
        let comps = unsafe { std::slice::from_raw_parts(image.comps, count) };
        let (width, height, precision) = (comps[0].w, comps[0].h, comps[0].prec);
        let mut components = Vec::with_capacity(count);
        for (index, comp) in comps.iter().enumerate() {
            if comp.data.is_null() || comp.w != width || comp.h != height {
                return Err(format!(
                    "the device returned component {index} as {}x{}, not the frame's {width}x{height}",
                    comp.w, comp.h
                ));
            }
            let stride = if comp.stride == 0 {
                width as usize
            } else {
                comp.stride as usize
            };
            let mut plane = Vec::with_capacity(width as usize * height as usize);
            for row in 0..height as usize {
                let start = unsafe { (comp.data as *const i32).add(row * stride) };
                plane.extend_from_slice(unsafe {
                    std::slice::from_raw_parts(start, width as usize)
                });
            }
            components.push(plane);
        }
        Ok(DecodedFrame {
            width,
            height,
            precision,
            components,
            chroma_subsampled: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::stereo::EyeArrangement;
    use super::super::{RGBA_SAMPLES_PER_PIXEL, RgbaSamples};
    use super::*;
    use std::time::Duration;

    const FULL: u8 = 0;
    const QUARTER: u8 = 2;

    fn frame(width: u32) -> CachedFrame {
        CachedFrame::Decoded(Arc::new(RgbaFrame {
            width,
            height: 1,
            samples: RgbaSamples::Eight(vec![0; width as usize * RGBA_SAMPLES_PER_PIXEL]),
            eyes: EyeArrangement::Single,
        }))
    }

    #[test]
    fn a_result_from_before_a_seek_is_discarded() {
        let mut cache = FrameCache::new();
        cache.restart(1);
        assert!(
            cache.store(1, 10, FULL, frame(2)),
            "the live generation stores"
        );
        cache.restart(2);
        assert!(
            !cache.store(1, 11, FULL, frame(2)),
            "the stale generation does not"
        );
        assert!(!cache.holds_at(11, FULL));
        assert!(!cache.holds_at(10, FULL), "a restart empties the cache");
    }

    #[test]
    fn a_result_from_before_a_scale_change_still_stores() {
        let mut cache = FrameCache::new();
        cache.restart(1);
        assert!(cache.store(1, 10, FULL, frame(8)));
        // the scale change only bumps the job generation
        assert!(
            cache.store(1, 11, FULL, frame(8)),
            "a frame decoded at the old scale is still a frame to show"
        );
        assert!(cache.holds_at(11, FULL));
        assert!(cache.store(2, 11, QUARTER, frame(2)));
        assert!(cache.holds_at(11, QUARTER));
        assert!(
            !cache.holds_at(11, FULL),
            "the new scale replaces the old one"
        );
        assert!(
            !cache.store(1, 11, FULL, frame(8)),
            "a late old-scale result does not replace the new scale"
        );
        assert_eq!(
            cache.decoded_at(11, QUARTER).map(|frame| frame.width),
            Some(2)
        );
        assert!(cache.decoded_at(11, FULL).is_none());
    }

    #[test]
    fn the_scale_a_frame_was_made_at_says_whether_it_is_wanted() {
        let mut cache = FrameCache::new();
        cache.store(0, 4, FULL, frame(8));
        cache.store(0, 5, FULL, CachedFrame::Failed("no".into()));
        assert!(cache.holds_at(4, FULL));
        assert!(!cache.holds_at(4, QUARTER), "the full-scale frame is stale");
        assert!(
            cache.holds_at(5, FULL),
            "a failure counts as held, or it is asked for again"
        );
        assert!(!cache.holds_at(6, FULL));
    }

    #[test]
    fn a_frame_counts_as_decoded_from_its_first_result_at_any_scale() {
        let mut cache = FrameCache::new();
        let before_any_result = Instant::now() - Duration::from_millis(1);
        cache.store(0, 4, FULL, frame(8));
        cache.store(0, 5, FULL, CachedFrame::Failed("no".into()));
        let after_the_first_results = Instant::now();
        cache.store(1, 4, QUARTER, frame(2));

        assert!(cache.decoded_by(4, after_the_first_results));
        assert!(!cache.decoded_by(4, before_any_result));
        assert!(
            !cache.decoded_by(5, Instant::now()),
            "a failure never decoded"
        );
        assert!(!cache.decoded_by(6, Instant::now()));
    }

    #[test]
    fn the_newest_decoded_frame_up_to_the_target_is_the_one_to_show() {
        let mut cache = FrameCache::new();
        for index in [3u64, 5, 8] {
            cache.store(0, index, FULL, frame(2));
        }
        cache.store(0, 7, FULL, CachedFrame::Failed("no".into()));
        assert_eq!(cache.newest_decoded_in(3, 8), Some(8));
        // 7 failed, so the answer falls back past it
        assert_eq!(cache.newest_decoded_in(3, 7), Some(5));
        assert_eq!(cache.newest_decoded_in(9, 12), None);
    }

    #[test]
    fn a_hand_off_moves_the_next_compositions_frames_to_the_front() {
        let mut cache = FrameCache::new();
        for index in 0u64..6 {
            cache.store(1, index, FULL, frame(index as u32 + 1));
        }
        cache.rebase(4, 2);
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.decoded(0).map(|held| held.width), Some(5));
        assert_eq!(cache.decoded(1).map(|held| held.width), Some(6));
        assert!(
            !cache.store(1, 2, FULL, frame(9)),
            "a decode still in flight from before the hand-off is dropped"
        );
        assert!(cache.store(2, 2, FULL, frame(9)));
    }

    #[test]
    fn a_replaced_queue_drops_only_its_own_frames() {
        let mut cache = FrameCache::new();
        for index in 0u64..6 {
            cache.store(1, index, FULL, frame(2));
        }
        cache.forget_from(4, 2);
        assert!(cache.holds_at(3, FULL));
        assert!(!cache.holds_at(4, FULL));
        assert!(!cache.store(1, 4, FULL, frame(2)));
    }

    #[test]
    fn presenting_keeps_only_the_frame_before_the_current_one() {
        let mut cache = FrameCache::new();
        for index in 0u64..6 {
            cache.store(0, index, FULL, frame(2));
        }
        cache.forget_before(3);
        assert!(!cache.holds_at(2, FULL));
        assert!(cache.holds_at(3, FULL));
        assert_eq!(cache.len(), 3);
    }

    #[cfg(feature = "jpeg2000")]
    fn cinema_2k_codestream() -> Vec<u8> {
        cinema_2k_codestream_of_frame(0)
    }

    #[cfg(feature = "jpeg2000")]
    fn cinema_2k_codestream_of_frame(frame_index: u32) -> Vec<u8> {
        const WIDTH: u32 = 2048;
        const HEIGHT: u32 = 1080;
        const CINEMA_2K_PROFILE: u16 = 0x0003;
        const DCI_RESOLUTIONS: u8 = 6;
        fixture_codestream(
            WIDTH,
            HEIGHT,
            CINEMA_2K_PROFILE,
            DCI_RESOLUTIONS,
            frame_index,
        )
    }

    #[test]
    fn a_deep_colour_job_renders_a_dcp_frame_at_sixteen_bits() {
        const QUARTER_SCALE: u8 = 2;
        let codestream = cinema_2k_codestream();
        let display = Display::Srgb(crate::colour::XyzToSrgb::new());
        let mxf = std::path::Path::new("deep.j2c");
        let job = |deep_colour| {
            decode_job(
                codestream.clone(),
                QUARTER_SCALE,
                DisplayRender::DcpXyz,
                mxf,
                &display,
                deep_colour,
            )
            .expect("decode")
        };
        let RgbaSamples::Eight(narrow) = job(false).samples else {
            panic!("the job without deep colour is not 8 bit");
        };
        let RgbaSamples::Sixteen(deep) = job(true).samples else {
            panic!("the deep colour job is not 16 bit");
        };
        assert_eq!(narrow.len(), deep.len());
        for (position, (narrow, deep)) in narrow.iter().zip(&deep).enumerate() {
            assert!(
                (deep >> 8).abs_diff(u16::from(*narrow)) <= 1,
                "sample {position} is {deep} at 16 bits and {narrow} at 8 bits"
            );
        }
    }

    #[cfg(any(feature = "grok-gpu", feature = "excalibur-gpu"))]
    fn imf_2k_codestream_of_frame(frame_index: u32) -> Vec<u8> {
        const WIDTH: u32 = 1920;
        const HEIGHT: u32 = 1080;
        const IMF_FRAME_RATE: f64 = 24.0;
        const IMF_BITS_PER_SECOND: u64 = 200_000_000;
        const IMF_RESOLUTIONS: u8 = 6;
        let profile = crate::j2k::imf_rsiz(
            crate::j2k::ImfProfile::for_raster(WIDTH, HEIGHT).expect("an IMF profile"),
            crate::j2k::imf_levels(WIDTH, HEIGHT, IMF_FRAME_RATE, IMF_BITS_PER_SECOND)
                .expect("IMF levels"),
        );
        let codestream = fixture_codestream(WIDTH, HEIGHT, profile, IMF_RESOLUTIONS, frame_index);
        let header = crate::j2k::parse_j2k_header(&codestream).expect("codestream header");
        assert_eq!(
            crate::j2k::J2kProfile::from(header.profile),
            crate::j2k::J2kProfile::Imf,
            "rsiz {:#06x} is not an IMF profile",
            header.profile
        );
        codestream
    }

    // noise, so the device's inverse wavelet and the cpu's disagree somewhere
    #[cfg(feature = "jpeg2000")]
    fn fixture_codestream(
        width: u32,
        height: u32,
        profile: u16,
        num_resolutions: u8,
        frame_index: u32,
    ) -> Vec<u8> {
        const TWELVE_BIT_MAX: i32 = 4095;
        const DCI_COMPRESSION_RATIO: f64 = 12.0;

        let samples = (width * height) as usize;
        let plane = |seed: u32| -> Vec<i32> {
            let seed = seed.wrapping_add(frame_index.wrapping_mul(31));
            (0..samples)
                .map(|index| {
                    let x = (index as u32 % width).wrapping_mul(seed.wrapping_add(7));
                    let y = (index as u32 / width).wrapping_mul(seed.wrapping_add(13));
                    ((x ^ y).wrapping_mul(2_654_435_761) >> 20) as i32 & TWELVE_BIT_MAX
                })
                .collect()
        };
        let params = crate::grok_encoder::CompressParams {
            irreversible: true,
            compression_ratio: DCI_COMPRESSION_RATIO,
            mct: false,
            xyz_source_gamma: None,
            profile,
            num_resolutions,
            ..crate::grok_encoder::CompressParams::default()
        };
        crate::grok_encoder::initialize(0);
        let directory = tempfile::tempdir().unwrap();
        let mut frame = Some(crate::grok_encoder::RawFrame::Planar {
            components: [plane(1), plane(2), plane(3)],
            width,
            height,
            precision: 12,
            index: 0,
        });
        let result = crate::grok_encoder::encode_pipeline(
            directory.path(),
            &params,
            1,
            &Arc::new(std::sync::atomic::AtomicBool::new(false)),
            &Arc::new(crate::grok_encoder::PhaseClocks::default()),
            |_| frame.take(),
            |_| {},
        );
        assert!(result.success, "fixture encode failed: {}", result.error);
        std::fs::read(directory.path().join("frame_00000000.j2c")).expect("fixture codestream")
    }

    #[cfg(all(feature = "jpeg2000", feature = "icc"))]
    fn display_p3(directory: &std::path::Path) -> Arc<Display> {
        let path = crate::colour::icc::tests::written(
            &crate::colour::icc::tests::display_p3_profile(),
            directory,
            "p3.icc",
        );
        Arc::new(Display::from_profile(Some(&path), Default::default()).unwrap())
    }

    #[cfg(all(feature = "jpeg2000", feature = "icc"))]
    #[test]
    fn a_profile_colours_dcp_frames_on_the_device_only_where_grok_takes_output_thresholds() {
        use device::{DeviceColour, device_colour};
        let directory = tempfile::tempdir().unwrap();
        let job = |render: DisplayRender, display: Arc<Display>| DecodeJob {
            generation: 0,
            frame_index: 0,
            codestream: Vec::new(),
            reduce: 0,
            render,
            mxf: PathBuf::from("run.j2c"),
            display,
            stereo: None,
            deep_colour: false,
        };
        let built_in = Arc::new(Display::Srgb(crate::colour::XyzToSrgb::new()));
        let profile = display_p3(directory.path());

        assert!(matches!(
            device_colour(&job(DisplayRender::DcpXyz, built_in)),
            DeviceColour::BuiltInSrgb
        ));
        assert!(matches!(
            device_colour(&job(DisplayRender::PlainRgb, profile.clone())),
            DeviceColour::Cpu
        ));
        let profiled = device_colour(&job(DisplayRender::DcpXyz, profile));
        #[cfg(device_output_thresholds)]
        assert!(matches!(profiled, DeviceColour::Profile(_)));
        #[cfg(not(device_output_thresholds))]
        assert!(
            matches!(profiled, DeviceColour::Cpu),
            "grok without output thresholds hands the frame back for the cpu to colour"
        );
    }

    // flat patches, so the device's and the cpu's inverse wavelets agree inside each one
    #[cfg(all(any(feature = "grok-gpu", feature = "excalibur-gpu"), feature = "icc"))]
    fn patches_codestream() -> (Vec<u8>, Vec<(u32, u32)>) {
        const WIDTH: u32 = 2048;
        const HEIGHT: u32 = 1080;
        const PATCH: u32 = 120;
        const MARGIN: u32 = 16;
        const CINEMA_2K_PROFILE: u16 = 0x0003;
        const DCI_RESOLUTIONS: u8 = 6;
        const DCI_COMPRESSION_RATIO: f64 = 12.0;
        const COLUMNS: u32 = WIDTH / PATCH;
        const ROWS: u32 = HEIGHT / PATCH;
        let code = |x: u32, y: u32, channel: u32| -> i32 {
            let (column, row) = ((x / PATCH).min(COLUMNS - 1), (y / PATCH).min(ROWS - 1));
            let step = 4095 / (COLUMNS + ROWS);
            [
                column * step + row * 40,
                row * step * 2,
                (COLUMNS - column) * step,
            ][channel as usize]
                .min(4095) as i32
        };
        let plane = |channel: u32| -> Vec<i32> {
            (0..WIDTH * HEIGHT)
                .map(|index| code(index % WIDTH, index / WIDTH, channel))
                .collect()
        };
        let params = crate::grok_encoder::CompressParams {
            irreversible: true,
            compression_ratio: DCI_COMPRESSION_RATIO,
            mct: false,
            xyz_source_gamma: None,
            profile: CINEMA_2K_PROFILE,
            num_resolutions: DCI_RESOLUTIONS,
            ..crate::grok_encoder::CompressParams::default()
        };
        crate::grok_encoder::initialize(0);
        let directory = tempfile::tempdir().unwrap();
        let mut frame = Some(crate::grok_encoder::RawFrame::Planar {
            components: [plane(0), plane(1), plane(2)],
            width: WIDTH,
            height: HEIGHT,
            precision: 12,
            index: 0,
        });
        let result = crate::grok_encoder::encode_pipeline(
            directory.path(),
            &params,
            1,
            &Arc::new(std::sync::atomic::AtomicBool::new(false)),
            &Arc::new(crate::grok_encoder::PhaseClocks::default()),
            |_| frame.take(),
            |_| {},
        );
        assert!(result.success, "fixture encode failed: {}", result.error);
        let codestream =
            std::fs::read(directory.path().join("frame_00000000.j2c")).expect("fixture codestream");
        let interiors = (0..ROWS)
            .flat_map(|row| (0..COLUMNS).map(move |column| (column, row)))
            .flat_map(|(column, row)| {
                (MARGIN..PATCH - MARGIN).flat_map(move |dy| {
                    (MARGIN..PATCH - MARGIN).map(move |dx| (column * PATCH + dx, row * PATCH + dy))
                })
            })
            .collect();
        (codestream, interiors)
    }

    #[cfg(all(any(feature = "grok-gpu", feature = "excalibur-gpu"), feature = "icc"))]
    #[test]
    fn a_profile_colours_a_dcp_batch_on_the_device_as_the_cpu_does() {
        const FRAMES: usize = 4;
        let _device = DEVICE_TESTS.lock().unwrap();
        let directory = tempfile::tempdir().unwrap();
        let profile = display_p3(directory.path());
        let (codestream, interiors) = patches_codestream();
        let codestreams = vec![codestream; FRAMES];

        crate::grok_encoder::use_cpu();
        let on_cpu = decode_run_through_a_pool(&codestreams, DisplayRender::DcpXyz, &profile);
        if let Err(reason) = crate::grok_encoder::use_gpu_from_environment() {
            panic!("{reason}");
        }
        let before = crate::grok_encoder::accelerated_frames();
        let on_device = decode_run_through_a_pool(&codestreams, DisplayRender::DcpXyz, &profile);
        let device_frames = crate::grok_encoder::accelerated_frames() - before;
        crate::grok_encoder::use_cpu();
        assert_eq!(
            device_frames, FRAMES as u64,
            "the device decoded {device_frames} frames"
        );

        let mut histogram = [0usize; 256];
        for (device, cpu) in on_device.iter().zip(&on_cpu) {
            for &(x, y) in &interiors {
                let at = ((y * device.width + x) as usize) * RGBA_SAMPLES_PER_PIXEL;
                for channel in 0..RGB_COMPONENT_COUNT {
                    let difference = eight_bit_samples(device)[at + channel]
                        .abs_diff(eight_bit_samples(cpu)[at + channel]);
                    histogram[usize::from(difference)] += 1;
                }
            }
        }
        let worst = histogram.iter().rposition(|count| *count > 0).unwrap_or(0);
        println!(
            "patch interiors: differences 0:{} 1:{} 2+:{}",
            histogram[0],
            histogram[1],
            histogram[2..].iter().sum::<usize>()
        );
        assert!(
            worst <= 1,
            "the device differs from the cpu by {worst} codes"
        );
    }

    #[cfg(feature = "jpeg2000")]
    #[test]
    fn a_device_that_returns_nothing_while_frames_wait_counts_as_stopped() {
        use device::{PipelineWait, pipeline_wait};
        assert_eq!(pipeline_wait(4, true), PipelineWait::Working);
        assert_eq!(pipeline_wait(5, true), PipelineWait::TailHeldBack);
        assert_eq!(
            pipeline_wait(19, false),
            PipelineWait::Working,
            "a queued frame keeps a slow device going"
        );
        assert_eq!(pipeline_wait(20, false), PipelineWait::DeviceStopped);
    }

    #[test]
    fn only_a_full_resolution_frame_goes_to_a_switched_on_device() {
        assert_eq!(route(0, true), Route::Device);
        assert_eq!(
            route(1, true),
            Route::Cpu,
            "a reduced decode stays on the cpu"
        );
        assert_eq!(route(0, false), Route::Cpu, "the plugin is off");
    }

    #[cfg(any(feature = "grok-gpu", feature = "excalibur-gpu"))]
    fn eight_bit_samples(frame: &RgbaFrame) -> &[u8] {
        let RgbaSamples::Eight(samples) = &frame.samples else {
            panic!("the frame is not 8 bit");
        };
        samples
    }

    // every frame of a run through a pool, in frame order
    #[cfg(any(feature = "grok-gpu", feature = "excalibur-gpu"))]
    fn decode_run_through_a_pool(
        codestreams: &[Vec<u8>],
        render: DisplayRender,
        display: &Arc<Display>,
    ) -> Vec<Arc<RgbaFrame>> {
        let (finished, done) = std::sync::mpsc::channel();
        let pool = DecodePool::start(finished);
        pool.restart(1);
        for (index, codestream) in codestreams.iter().enumerate() {
            pool.submit(DecodeJob {
                generation: 1,
                frame_index: index as u64,
                codestream: codestream.clone(),
                reduce: 0,
                render,
                mxf: PathBuf::from("run.j2c"),
                display: display.clone(),
                stereo: None,
                deep_colour: false,
            });
        }
        for _ in 0..codestreams.len() {
            done.recv_timeout(Duration::from_secs(60))
                .expect("a frame within a minute");
        }
        (0..codestreams.len() as u64)
            .map(|index| {
                pool.decoded(index)
                    .unwrap_or_else(|| panic!("frame {index}: {:?}", pool.failure(index)))
            })
            .collect()
    }

    // one device, one playback lease: two device tests at once would put one on the cpu
    #[cfg(any(feature = "grok-gpu", feature = "excalibur-gpu"))]
    static DEVICE_TESTS: std::sync::Mutex<()> = std::sync::Mutex::new(());

    // one 12 bit code of wavelet rounding on the device becomes several codes of 255 near black
    #[cfg(any(feature = "grok-gpu", feature = "excalibur-gpu"))]
    fn the_device_pool_shows_what_the_cpu_pool_shows(
        codestreams: &[Vec<u8>],
        render: DisplayRender,
        tolerance: usize,
    ) {
        const SAMPLES_OVER_ONE_CODE_PER_MILLION: usize = 1000;
        let frames = codestreams.len();
        crate::grok_encoder::use_cpu();
        let built_in = Arc::new(Display::Srgb(crate::colour::XyzToSrgb::new()));
        let on_cpu = decode_run_through_a_pool(codestreams, render, &built_in);

        if let Err(reason) = crate::grok_encoder::use_gpu_from_environment() {
            panic!("{reason}");
        }
        let before = crate::grok_encoder::accelerated_frames();
        let on_device = decode_run_through_a_pool(codestreams, render, &built_in);
        let device_frames = crate::grok_encoder::accelerated_frames() - before;
        crate::grok_encoder::use_cpu();
        assert_eq!(
            device_frames, frames as u64,
            "the device decoded {device_frames} of {frames} frames"
        );

        for (index, (device, cpu)) in on_device.iter().zip(&on_cpu).enumerate() {
            assert_eq!(
                (device.width, device.height),
                (cpu.width, cpu.height),
                "frame {index}"
            );
            assert!(
                eight_bit_samples(device)[RGB_COMPONENT_COUNT..]
                    .iter()
                    .step_by(RGBA_SAMPLES_PER_PIXEL)
                    .all(|alpha| *alpha == super::super::OPAQUE_ALPHA),
                "frame {index}: the device left a frame with a transparent pixel"
            );
            let mut histogram = [0usize; 256];
            let mut first_large = None;
            // alpha is 255 on both sides and would flatter the statistics
            let pixels = eight_bit_samples(device)
                .as_chunks::<RGBA_SAMPLES_PER_PIXEL>()
                .0
                .iter()
                .zip(
                    eight_bit_samples(cpu)
                        .as_chunks::<RGBA_SAMPLES_PER_PIXEL>()
                        .0,
                );
            for (pixel_index, (device_pixel, cpu_pixel)) in pixels.enumerate() {
                for channel in 0..RGB_COMPONENT_COUNT {
                    let (a, b) = (device_pixel[channel], cpu_pixel[channel]);
                    let difference = (i32::from(a) - i32::from(b)).unsigned_abs() as usize;
                    histogram[difference] += 1;
                    if difference > tolerance && first_large.is_none() {
                        first_large = Some((pixel_index * RGBA_SAMPLES_PER_PIXEL + channel, a, b));
                    }
                }
            }
            let colour_samples: usize = histogram.iter().sum();
            let worst = histogram.iter().rposition(|count| *count > 0).unwrap_or(0);
            let over_one: usize = histogram[2..].iter().sum();
            println!(
                "frame {index}: differences 0:{} 1:{} 2:{} 3:{} 4+:{}, first over tolerance {:?}",
                histogram[0],
                histogram[1],
                histogram[2],
                histogram[3],
                histogram[4..].iter().sum::<usize>(),
                first_large
            );
            assert!(
                worst <= tolerance,
                "frame {index}: device and cpu renders differ by {worst} of 255"
            );
            assert!(
                over_one * 1_000_000 <= colour_samples * SAMPLES_OVER_ONE_CODE_PER_MILLION,
                "frame {index}: {over_one} of {colour_samples} samples differ by more than one code"
            );
        }
    }

    #[cfg(any(feature = "grok-gpu", feature = "excalibur-gpu"))]
    #[test]
    fn a_dcp_batch_renders_on_the_device_as_the_cpu_pool_does() {
        let _device = DEVICE_TESTS.lock().unwrap();
        const FRAMES: u32 = 12;
        const EIGHT_BIT_TOLERANCE: usize = 8;
        let codestreams: Vec<Vec<u8>> = (0..FRAMES).map(cinema_2k_codestream_of_frame).collect();
        the_device_pool_shows_what_the_cpu_pool_shows(
            &codestreams,
            DisplayRender::DcpXyz,
            EIGHT_BIT_TOLERANCE,
        );
    }

    #[cfg(any(feature = "grok-gpu", feature = "excalibur-gpu"))]
    #[test]
    fn frames_of_another_size_stay_on_the_device() {
        let _device = DEVICE_TESTS.lock().unwrap();
        const FRAMES_OF_EACH_SIZE: u32 = 4;
        const CINEMA_2K_PROFILE: u16 = 0x0003;
        const DCI_RESOLUTIONS: u8 = 6;
        const EIGHT_BIT_TOLERANCE: usize = 8;
        let codestreams: Vec<Vec<u8>> = [(1998, 1080), (2048, 858)]
            .into_iter()
            .flat_map(|(width, height)| {
                (0..FRAMES_OF_EACH_SIZE).map(move |index| {
                    fixture_codestream(width, height, CINEMA_2K_PROFILE, DCI_RESOLUTIONS, index)
                })
            })
            .collect();
        the_device_pool_shows_what_the_cpu_pool_shows(
            &codestreams,
            DisplayRender::DcpXyz,
            EIGHT_BIT_TOLERANCE,
        );
    }

    // one 12 bit code through the Rec.2020 red row's 1.66 gain is 13 codes out of black
    #[cfg(any(feature = "grok-gpu", feature = "excalibur-gpu"))]
    #[test]
    fn an_imf_batch_renders_on_the_device_as_the_cpu_pool_does() {
        let _device = DEVICE_TESTS.lock().unwrap();
        const FRAMES: u32 = 12;
        const EIGHT_BIT_TOLERANCE: usize = 16;
        let colour = crate::preview_colour::PictureColour {
            primaries: crate::preview_colour::DisplayPrimaries::Bt2020,
            transfer: crate::preview_colour::DisplayTransfer::Pq,
            mastering_display_max_luminance: Some(10_000_000),
            descriptor_says_ycbcr: false,
            luma_coefficients: None,
        };
        let codestreams: Vec<Vec<u8>> = (0..FRAMES).map(imf_2k_codestream_of_frame).collect();
        the_device_pool_shows_what_the_cpu_pool_shows(
            &codestreams,
            DisplayRender::Imf(colour),
            EIGHT_BIT_TOLERANCE,
        );
    }

    // POSTKIT_BENCH_SOURCE names a DCP directory, a picture MXF or a codestream directory
    #[cfg(feature = "jpeg2000")]
    #[test]
    #[ignore = "a measurement, not a check"]
    fn one_frame_of_the_bench_source_costs_on_the_host_and_the_device() {
        const RUNS: u32 = 10;
        let source = std::env::var("POSTKIT_BENCH_SOURCE").expect("POSTKIT_BENCH_SOURCE");
        let mut timeline =
            super::super::timeline::Timeline::open(std::path::Path::new(&source), None, &[])
                .expect("open");
        let (codestream, render, mxf) = timeline
            .codestream(0, super::super::timeline::StereoscopicPhase::Left)
            .expect("frame 0");
        crate::grok_encoder::initialize(0);
        println!(
            "{}x{}, {} frames, frame 0 is {} bytes",
            timeline.width,
            timeline.height,
            timeline.frame_count,
            codestream.len()
        );
        let display = Display::Srgb(crate::colour::XyzToSrgb::new());
        let milliseconds = |label: &str, step: &mut dyn FnMut()| {
            let start = std::time::Instant::now();
            for _ in 0..RUNS {
                step();
            }
            println!(
                "{label}: {:.1} ms",
                start.elapsed().as_secs_f64() * 1000.0 / f64::from(RUNS)
            );
        };

        milliseconds("decode, one grok thread", &mut || {
            let decoded =
                crate::grok_decoder::decode_on_cpu(codestream.clone(), 0, SINGLE_DECODE_THREAD)
                    .expect("decode");
            std::hint::black_box(decoded);
        });
        milliseconds("decode, grok's pool", &mut || {
            let decoded = crate::grok_decoder::decode_on_cpu(
                codestream.clone(),
                0,
                preview::GROK_SHARED_THREAD_POOL,
            )
            .expect("decode");
            std::hint::black_box(decoded);
        });
        let decoded =
            crate::grok_decoder::decode_on_cpu(codestream.clone(), 0, SINGLE_DECODE_THREAD)
                .expect("decode");
        milliseconds("pack to xyz12le", &mut || {
            std::hint::black_box(decoded.to_xyz12le().expect("pack"));
        });
        let raw = decoded.to_xyz12le().expect("pack");
        let mut rgb8 = Vec::new();
        milliseconds("display transform, xyz12le to rgb8", &mut || {
            display.apply(&raw, &mut rgb8);
            std::hint::black_box(&rgb8);
        });
        milliseconds("decode_job, decode and colour on one thread", &mut || {
            let frame =
                decode_job(codestream.clone(), 0, render, &mxf, &display, false).expect("decode");
            std::hint::black_box(frame);
        });

        #[cfg(any(feature = "grok-gpu", feature = "excalibur-gpu"))]
        match crate::grok_encoder::use_gpu_from_environment() {
            Ok(()) => {
                let before = crate::grok_encoder::accelerated_frames();
                milliseconds("decode on the device", &mut || {
                    let decoded =
                        crate::grok_decoder::decode(codestream.clone(), 0).expect("decode");
                    std::hint::black_box(decoded);
                });
                let device_frames = crate::grok_encoder::accelerated_frames() - before;
                println!("the device took {device_frames} of {RUNS} decodes");
                crate::grok_encoder::use_cpu();
            }
            Err(reason) => println!("no device numbers: {reason}"),
        }
    }

    #[cfg(feature = "jpeg2000")]
    #[test]
    #[ignore = "a measurement, not a check"]
    fn one_frame_of_2k_cinema_decodes_and_composes_in() {
        const RUNS: u32 = 20;
        let codestream = cinema_2k_codestream();
        let display = Display::Srgb(crate::colour::XyzToSrgb::new());
        let path = std::path::Path::new("bench.j2c");
        println!("codestream is {} bytes", codestream.len());
        for reduce in 0..=2u8 {
            let start = std::time::Instant::now();
            let mut size = (0, 0);
            for _ in 0..RUNS {
                let frame = decode_job(
                    codestream.clone(),
                    reduce,
                    DisplayRender::DcpXyz,
                    path,
                    &display,
                    false,
                )
                .expect("decode");
                size = (frame.width, frame.height);
                std::hint::black_box(frame);
            }
            println!(
                "reduce {reduce}: {:.1} ms a frame at {}x{}",
                start.elapsed().as_secs_f64() * 1000.0 / f64::from(RUNS),
                size.0,
                size.1
            );
        }

        // grok's own pool, what the still path takes and what this trades away
        let start = std::time::Instant::now();
        for _ in 0..RUNS {
            let frame = preview::display_frame_from_codestream(
                codestream.clone(),
                0,
                preview::GROK_SHARED_THREAD_POOL,
                FrameRender::Dcp(&display),
                path,
            )
            .expect("decode");
            std::hint::black_box(frame.data.clone());
        }
        println!(
            "reduce 0 on grok's shared pool: {:.1} ms a frame",
            start.elapsed().as_secs_f64() * 1000.0 / f64::from(RUNS)
        );
    }

    // after a kernel fault every cuda call fails, so a frame sent back to the cpu crashed the app
    #[cfg(any(feature = "grok-gpu", feature = "excalibur-gpu"))]
    #[test]
    fn a_cpu_pool_frame_stays_off_the_device_with_the_gpu_on() {
        let _device = DEVICE_TESTS.lock().unwrap();
        crate::grok_encoder::initialize(0);
        if let Err(reason) = crate::grok_encoder::use_gpu_from_environment() {
            panic!("{reason}");
        }
        let codestream = cinema_2k_codestream_of_frame(0);
        let display = Display::Srgb(crate::colour::XyzToSrgb::new());
        let before = crate::grok_encoder::accelerated_frames();
        let decoded = decode_job(
            codestream,
            0,
            DisplayRender::DcpXyz,
            std::path::Path::new("frame.j2c"),
            &display,
            false,
        );
        let device_frames = crate::grok_encoder::accelerated_frames() - before;
        crate::grok_encoder::use_cpu();
        decoded.expect("the frame decodes");
        assert_eq!(device_frames, 0, "the cpu pool decoded on the device");
    }

    // the app drops the pool on exit while frames are in flight, and the plugin's tail
    // has to drain then instead of holding the process's cuda teardown
    #[cfg(any(feature = "grok-gpu", feature = "excalibur-gpu"))]
    #[test]
    fn dropping_the_pool_ends_a_running_device_batch_promptly() {
        let _device = DEVICE_TESTS.lock().unwrap();
        const FRAMES: u32 = 24;
        const DROP_BUDGET: Duration = Duration::from_secs(5);
        let codestreams: Vec<Vec<u8>> = (0..FRAMES).map(cinema_2k_codestream_of_frame).collect();
        if let Err(reason) = crate::grok_encoder::use_gpu_from_environment() {
            panic!("{reason}");
        }
        let before = crate::grok_encoder::accelerated_frames();
        let (finished, done) = std::sync::mpsc::channel();
        let pool = DecodePool::start(finished);
        pool.restart(1);
        for (index, codestream) in codestreams.iter().enumerate() {
            pool.submit(DecodeJob {
                generation: 1,
                frame_index: index as u64,
                codestream: codestream.clone(),
                reduce: 0,
                render: DisplayRender::DcpXyz,
                mxf: PathBuf::from("run.j2c"),
                display: Arc::new(Display::Srgb(crate::colour::XyzToSrgb::new())),
                stereo: None,
                deep_colour: false,
            });
        }
        done.recv_timeout(Duration::from_secs(60))
            .expect("the batch delivers a first frame");
        let dropped_at = std::time::Instant::now();
        drop(pool);
        let took = dropped_at.elapsed();
        let device_frames = crate::grok_encoder::accelerated_frames() - before;
        crate::grok_encoder::use_cpu();
        assert!(device_frames > 0, "the batch never ran on the device");
        assert!(took < DROP_BUDGET, "dropping the pool took {took:?}");
    }

    #[cfg(feature = "jpeg2000")]
    #[test]
    #[ignore = "a measurement, not a check"]
    fn the_pool_sustains_frames_a_second_at_full_resolution() {
        let frames: u64 = std::env::var("POSTKIT_BENCH_FRAMES")
            .ok()
            .and_then(|count| count.parse().ok())
            .unwrap_or(96);
        let (codestream, render) = match std::env::var("POSTKIT_BENCH_SOURCE") {
            Ok(source) => {
                let mut timeline = super::super::timeline::Timeline::open(
                    std::path::Path::new(&source),
                    None,
                    &[],
                )
                .expect("open");
                let (codestream, render, _mxf) = timeline
                    .codestream(0, super::super::timeline::StereoscopicPhase::Left)
                    .expect("frame 0");
                (codestream, render)
            }
            Err(_) => (cinema_2k_codestream(), DisplayRender::DcpXyz),
        };
        let built_in = Arc::new(Display::Srgb(crate::colour::XyzToSrgb::new()));
        #[cfg(feature = "icc")]
        let profile_directory = tempfile::tempdir().unwrap();
        #[cfg(feature = "icc")]
        let display_p3 = {
            let path = crate::colour::icc::tests::written(
                &crate::colour::icc::tests::display_p3_profile(),
                profile_directory.path(),
                "p3.icc",
            );
            Arc::new(Display::from_profile(Some(&path), Default::default()).unwrap())
        };
        // a pair arrangement decodes the codestream as both eyes of every frame
        let sustain = |label: &str, display: &Arc<Display>, pairs: Option<EyeArrangement>| {
            use super::super::timeline::StereoscopicPhase;
            let (finished, _drain) = std::sync::mpsc::channel();
            let pool = DecodePool::start(finished);
            let start = std::time::Instant::now();
            for frame_index in 0..frames {
                let pair = pairs.map(crate::grok_player::stereo::StereoPair::new);
                let eyes = match pair {
                    Some(_) => [StereoscopicPhase::Left, StereoscopicPhase::Right].as_slice(),
                    None => [StereoscopicPhase::Left].as_slice(),
                };
                for eye in eyes {
                    pool.submit(DecodeJob {
                        generation: 0,
                        frame_index,
                        codestream: codestream.clone(),
                        reduce: 0,
                        render,
                        mxf: std::path::PathBuf::from("bench.j2c"),
                        display: display.clone(),
                        stereo: pair.clone().map(|pair| StereoHalf { pair, eye: *eye }),
                        deep_colour: false,
                    });
                }
            }
            // a device batch holds its last frames until it drains, which the full count includes
            const MOST_FRAMES_PERCENT: u64 = 90;
            let most_frames = frames * MOST_FRAMES_PERCENT / 100;
            let mut first_frame_after = None;
            let mut most_frames_after = None;
            while (pool.cached_frame_count() as u64) < frames {
                let cached = pool.cached_frame_count() as u64;
                if first_frame_after.is_none() && cached > 0 {
                    first_frame_after = Some(start.elapsed().as_secs_f64());
                }
                if most_frames_after.is_none() && cached >= most_frames {
                    most_frames_after = Some(start.elapsed().as_secs_f64());
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            let elapsed = start.elapsed().as_secs_f64();
            let first = first_frame_after.unwrap_or(elapsed);
            let most = most_frames_after.unwrap_or(elapsed);
            println!(
                "{label}: {frames} frames in {elapsed:.2} s, {:.1} frames a second on {} workers, first frame after {first:.2} s, {:.1} frames a second after it, {:.1} up to {MOST_FRAMES_PERCENT} percent, decode capacity reads {:.1}",
                frames as f64 / elapsed,
                pool.worker_count,
                (frames - 1) as f64 / (elapsed - first).max(1e-9),
                (most_frames - 1) as f64 / (most - first).max(1e-9),
                pool.decode_capacity_fps().unwrap_or(f64::NAN)
            );
        };
        crate::grok_encoder::use_cpu();
        sustain("cpu pool", &built_in, None);
        sustain(
            "cpu pool, both eyes side by side",
            &built_in,
            Some(EyeArrangement::SideBySide),
        );
        #[cfg(feature = "icc")]
        sustain("cpu pool, Display P3 profile", &display_p3, None);

        #[cfg(any(feature = "grok-gpu", feature = "excalibur-gpu"))]
        match crate::grok_encoder::use_gpu_from_environment() {
            Ok(()) => {
                let before = crate::grok_encoder::accelerated_frames();
                sustain("device batch", &built_in, None);
                println!(
                    "the device took {} of {frames} decodes",
                    crate::grok_encoder::accelerated_frames() - before
                );
                #[cfg(feature = "icc")]
                {
                    let before = crate::grok_encoder::accelerated_frames();
                    sustain("device batch, Display P3 profile", &display_p3, None);
                    println!(
                        "the device took {} of {frames} decodes",
                        crate::grok_encoder::accelerated_frames() - before
                    );
                }
                let before = crate::grok_encoder::accelerated_frames();
                sustain(
                    "device batch, both eyes side by side",
                    &built_in,
                    Some(EyeArrangement::SideBySide),
                );
                println!(
                    "the device took {} of {} eye decodes",
                    crate::grok_encoder::accelerated_frames() - before,
                    frames * 2
                );
                crate::grok_encoder::use_cpu();
            }
            Err(reason) => println!("no device numbers: {reason}"),
        }
    }

    #[test]
    fn samples_scale_to_eight_bits_from_their_own_precision() {
        assert_eq!(to_eight_bits(4095, 12), 255);
        assert_eq!(to_eight_bits(2048, 12), 128);
        assert_eq!(to_eight_bits(0, 12), 0);
        assert_eq!(to_eight_bits(255, 8), 255);
        assert_eq!(to_eight_bits(3, 2), 255);
        assert_eq!(to_eight_bits(-7, 12), 0);
    }
}
