use super::excalibur_codec::{
    PixelConversion, codestream_options, interleaved_samples, rgb_conversion, xyz_conversion,
};
use super::*;
use crate::encode::YuvMatrix;
use ::excalibur::Error;
use ::excalibur::gpu::{self, Device, FrameShape, LogLevel, Plane, Settings, Source};

const BYTES_PER_RGB48_PIXEL: usize = 6;
// the plugin has an X'Y'Z' kernel for RGB of this depth only
const DEVICE_XYZ_SOURCE_PRECISION: u8 = 16;

static ACTIVE_DEVICE: Mutex<Option<Device>> = Mutex::new(None);

pub(crate) fn active_device() -> Option<Device> {
    *ACTIVE_DEVICE.lock().expect("active device lock")
}

pub fn use_gpu() -> Result<(), String> {
    use_gpu_with_authentication(None, None, 0)
}

pub fn use_gpu_with_authentication(
    license: Option<&str>,
    registration_url: Option<&str>,
    encode_threads: u32,
) -> Result<(), String> {
    let settings = Settings {
        license: license.filter(|value| !value.is_empty()),
        registration_url: registration_url.filter(|value| !value.is_empty()),
        threads: encode_threads,
    };
    let device =
        Device::open(&plugin_path()?, settings, log_plugin_message).map_err(|e| match e {
            Error::Device { detail } => gpu_plugin_failure_text(&detail),
            e => e.to_string(),
        })?;
    *ACTIVE_DEVICE.lock().expect("active device lock") = Some(device);
    Ok(())
}

fn plugin_path() -> Result<PathBuf, String> {
    if std::env::var_os("GRK_NO_PLUGIN").is_some() {
        return Err("the GPU plugin did not initialise: GRK_NO_PLUGIN is set".to_string());
    }
    let directory = match std::env::var_os("GRK_PLUGIN_PATH") {
        Some(directory) => PathBuf::from(directory),
        None => std::env::current_exe()
            .ok()
            .and_then(|executable| executable.parent().map(Path::to_path_buf))
            .ok_or("the GPU plugin did not initialise: this executable has no known directory")?,
    };
    let path = directory.join(GPU_PLUGIN_FILE_NAME);
    if !path.is_file() {
        return Err(format!(
            "the GPU plugin did not initialise: there is no {}. GRK_PLUGIN_PATH names the \
             directory it is in",
            path.display()
        ));
    }
    Ok(path)
}

fn log_plugin_message(level: LogLevel, message: &str) {
    match level {
        LogLevel::Info => tracing::debug!("GPU plugin: {message}"),
        LogLevel::Warning => tracing::warn!("{message}"),
        LogLevel::Error => tracing::error!("{message}"),
    }
}

pub fn use_cpu() {
    *ACTIVE_DEVICE.lock().expect("active device lock") = None;
}

pub fn gpu_active() -> bool {
    active_device().is_some()
}

pub fn accelerated_frames() -> u64 {
    BATCH_ACCELERATED_FRAMES.load(Ordering::Relaxed)
}

pub(super) struct Batch {
    input: BatchInput,
    // the device is free for the player only once the batch has ended
    _lease: crate::device_lease::EncodeLease<'static>,
}

pub(super) struct BatchInput {
    batch: gpu::Batch,
    width: u32,
    height: u32,
    host_conversion: HostConversion,
}

#[derive(Clone, Copy)]
enum HostConversion {
    None,
    Rgb { precision: u8, bits_to_drop: u8 },
    Xyz { precision: u8, gamma: f32 },
}

impl Batch {
    pub fn begin(
        frame: &RawFrame,
        params: &CompressParams,
        writer_tx: &std::sync::mpsc::SyncSender<EncodedFrame>,
        error_flag: &Arc<AtomicBool>,
        first_error: &Arc<Mutex<String>>,
        input_queue: &Arc<BoundedQueue<RawFrame>>,
    ) -> Result<Option<Self>, String> {
        let Some(device) = active_device() else {
            return Ok(None);
        };
        let (rsiz, image_precision, bits_to_drop) = frame_encoding_shape(frame, params)?;
        let precision = grok_image_precision(rsiz, image_precision);
        let gamma = params.xyz_source_gamma;
        let mut shape = FrameShape {
            width: frame.width(),
            height: frame.height(),
            source: Source::Rgb16,
            source_precision: frame.precision(),
            precision,
            xyz_source_gamma: gamma,
        };
        let host_conversion = match (frame, gamma) {
            (RawFrame::PlanarYuv { format, .. }, _) => {
                shape.source = Source::Yuv {
                    chroma_is_half_height: format.pixel_format.chroma_is_half_height(),
                    matrix: match format.matrix {
                        YuvMatrix::Bt601 => gpu::YuvMatrix::Bt601,
                        YuvMatrix::Bt709 => gpu::YuvMatrix::Bt709,
                        YuvMatrix::Bt2020 => gpu::YuvMatrix::Bt2020,
                    },
                    full_range: format.full_range,
                };
                shape.source_precision = format.pixel_format.bit_depth();
                HostConversion::None
            }
            (_, Some(_)) if frame.precision() == DEVICE_XYZ_SOURCE_PRECISION => {
                HostConversion::None
            }
            (_, None) if frame.precision() == precision => HostConversion::None,
            (
                RawFrame::Packed {
                    order: SampleOrder::Little,
                    ..
                },
                _,
            ) => return Ok(None),
            (_, Some(gamma)) => HostConversion::Xyz { precision, gamma },
            (_, None) => HostConversion::Rgb {
                precision,
                bits_to_drop,
            },
        };
        if !matches!(host_conversion, HostConversion::None) {
            shape.source_precision = precision;
            shape.xyz_source_gamma = None;
        }

        let (profile, options) = codestream_options(
            &[(frame.width(), frame.height()); 3],
            precision,
            rsiz,
            params,
            rate_allocation(frame, params)?,
        )?;
        let collector = BatchCollector {
            params: params.clone(),
            latest_raised: LatestRaisedCodestream::default(),
            writer_tx: writer_tx.clone(),
            error_flag: error_flag.clone(),
            first_error: first_error.clone(),
            input_queue: input_queue.clone(),
        };
        let lease = crate::device_lease::DEVICE_LEASE.acquire_for_encode();
        let batch = device
            .begin_batch(
                shape,
                &options,
                profile.as_ref(),
                move |index, codestream| {
                    if codestream.is_ok() {
                        count_batch_accelerated_frame();
                    }
                    collector.collect(index as u64, codestream.map_err(|e| e.to_string()));
                },
            )
            .map_err(|e| e.to_string())?;
        let Some(batch) = batch else {
            tracing::info!(
                width = frame.width(),
                height = frame.height(),
                precision,
                rsiz = format!("{rsiz:#06x}"),
                "the GPU plugin does not take this frame shape or these compression parameters"
            );
            return Ok(None);
        };
        if shape.xyz_source_gamma.is_some() && !batch.transforms_to_xyz() {
            return Ok(None);
        }
        tracing::info!(
            colour_transform_on_device = batch.transforms_to_xyz(),
            "the GPU plugin batch is running"
        );
        Ok(Some(Self {
            input: BatchInput {
                batch,
                width: shape.width,
                height: shape.height,
                host_conversion,
            },
            _lease: lease,
        }))
    }

    pub fn input(&self) -> &BatchInput {
        &self.input
    }

    pub fn end(self) -> Result<(), String> {
        self.input.batch.end().map_err(|e| e.to_string())
    }
}

pub(super) fn submit_frame_to_batch(frame: &RawFrame, input: &BatchInput) -> Result<(), String> {
    if (frame.width(), frame.height()) != (input.width, input.height) {
        return Err(format!(
            "the batch was begun at {}x{} and this frame is {}x{}",
            input.width,
            input.height,
            frame.width(),
            frame.height()
        ));
    }
    let submit = |planes: &[Plane]| {
        input
            .batch
            .submit(frame.index() as usize, planes)
            .map_err(|e| e.to_string())
    };
    let row_bytes = frame.width() as usize * BYTES_PER_RGB48_PIXEL;
    let submit_interleaved = |data: &[u8]| {
        submit(&[Plane {
            data,
            stride: row_bytes,
        }])
    };
    let submit_converted =
        |convert: &PixelConversion| submit_interleaved(&interleaved_samples(frame, convert)?);
    match (frame, input.host_conversion) {
        (RawFrame::PlanarYuv { data, format, .. }, _) => {
            let layout = format
                .pixel_format
                .plane_layout(frame.width(), frame.height());
            if data.len() < layout.frame_bytes {
                return Err(format!(
                    "a {} frame at {}x{} is {} bytes and this one is {}",
                    format.pixel_format.ffmpeg_name(),
                    frame.width(),
                    frame.height(),
                    layout.frame_bytes,
                    data.len()
                ));
            }
            submit(
                &[
                    (layout.luma_offset, layout.luma_width),
                    (layout.blue_chroma_offset, layout.chroma_width),
                    (layout.red_chroma_offset, layout.chroma_width),
                ]
                .map(|(offset, width)| Plane {
                    data: &data[offset..],
                    stride: width as usize * layout.bytes_per_sample,
                }),
            )
        }
        (
            RawFrame::Packed {
                data,
                order: SampleOrder::Little,
                ..
            },
            HostConversion::None,
        ) => submit_interleaved(data),
        (_, HostConversion::None) => submit_converted(&|pixel| pixel),
        (
            _,
            HostConversion::Rgb {
                precision,
                bits_to_drop,
            },
        ) => submit_converted(&rgb_conversion(frame, precision, bits_to_drop)?),
        (_, HostConversion::Xyz { precision, gamma }) => {
            submit_converted(&xyz_conversion(frame, precision, gamma)?)
        }
    }
}
