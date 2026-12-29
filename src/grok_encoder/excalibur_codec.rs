use super::*;
use crate::colour::{ColourSpace, DcdmTransform};
use ::excalibur::codestream::Progression;
use ::excalibur::decode::{Component, Image};
use ::excalibur::encode::{Layer, Options};
use ::excalibur::profile::{self, CinemaLimits, Family, Profile};

const DCI_COMPONENT_BYTES_PER_SECOND: u64 = 25_000_000;
const CINEMA_4K_GUARD_BITS: u8 = 2;
const SIXTEEN_BIT_MAXIMUM: u32 = u16::MAX as u32;
// seven 4K film frames lost at most 0.001 dB when up to 0.25 percent of the target was left unused
const UNUSED_TARGET_FRACTION: f64 = 0.0025;

pub(super) fn compress_frame_once(
    frame: &RawFrame,
    params: &CompressParams,
    allocation: Allocation,
    _slope_hint: &AtomicU16,
    _output_buf: &mut Vec<u8>,
) -> Result<Vec<u8>, String> {
    let (rsiz, image_precision, bits_to_drop) = frame_encoding_shape(frame, params)?;
    let codestream_precision = grok_image_precision(rsiz, image_precision);
    let components = match params.xyz_source_gamma {
        Some(gamma) => planar_samples(frame, &xyz_conversion(frame, codestream_precision, gamma)?)?,
        None => planar_samples(
            frame,
            &rgb_conversion(frame, codestream_precision, bits_to_drop)?,
        )?,
    };
    let image = Image {
        components: components
            .into_iter()
            .map(|data| Component {
                width: frame.width(),
                height: frame.height(),
                precision: codestream_precision,
                signed: false,
                data,
            })
            .collect(),
    };
    compress_image(&image, Vec::new(), rsiz, params, allocation)
}

pub fn compress_yuv422_frame(
    planes: [&[i32]; 3],
    width: u32,
    height: u32,
    precision: u8,
    params: &CompressParams,
) -> Result<Vec<u8>, String> {
    let shape = yuv422_plane_shapes(planes, width, height)?;
    let rsiz = crate::j2k::rsiz_for_raster(params.profile, width, height)?;
    let image = Image {
        components: planes
            .iter()
            .zip(shape)
            .map(|(plane, (plane_width, plane_height, _, _))| Component {
                width: plane_width,
                height: plane_height,
                precision,
                signed: false,
                data: plane.to_vec(),
            })
            .collect(),
    };
    let subsampling = shape.iter().map(|&(_, _, dx, dy)| (dx, dy)).collect();
    let allocation = Allocation::Ratio {
        ratio: params.compression_ratio,
        max_bytes: params.codestream_byte_cap.unwrap_or(0),
    };
    compress_image(&image, subsampling, rsiz, params, allocation)
}

fn compress_image(
    image: &Image,
    subsampling: Vec<(u8, u8)>,
    rsiz: u16,
    params: &CompressParams,
    allocation: Allocation,
) -> Result<Vec<u8>, String> {
    let sizes: Vec<(u32, u32)> = image
        .components
        .iter()
        .map(|component| (component.width, component.height))
        .collect();
    let precision = image.components[0].precision;
    let (profile, mut options) = codestream_options(&sizes, precision, rsiz, params, allocation)?;
    options.subsampling = subsampling;
    let max_bytes = options.max_bytes;
    let codestream = match &profile {
        Some(profile) => profile::encode(image, &options, profile),
        None => ::excalibur::encode::encode(image, &options),
    };
    codestream.map_err(|error| match (error, max_bytes) {
        (::excalibur::Error::ByteLimits { .. }, Some(cap)) => format!(
            "excalibur cannot fit a frame under the {cap} byte per-frame cap: lower the bitrate"
        ),
        (error, _) => format!("excalibur could not compress the frame: {error}"),
    })
}

pub(super) fn codestream_options(
    component_sizes: &[(u32, u32)],
    precision: u8,
    rsiz: u16,
    params: &CompressParams,
    allocation: Allocation,
) -> Result<(Option<Profile>, Options), String> {
    if params.num_layers != 1 {
        return Err(format!(
            "excalibur frames are written with one quality layer, not {}",
            params.num_layers
        ));
    }
    let frames_per_second = params.edit_rate.as_f64();
    let mut profile = codestream_profile(rsiz, params.irreversible)?;
    let mut max_bytes = params.codestream_byte_cap;
    let mut layer = Layer::All;
    match allocation {
        Allocation::Ratio {
            ratio,
            max_bytes: ratio_cap,
        } => {
            if ratio > 1.0 {
                layer = Layer::Ratio(ratio);
            }
            if ratio_cap > 0 {
                max_bytes = Some(ratio_cap);
            }
        }
        Allocation::Quality { psnr } => layer = Layer::Psnr(psnr),
    }
    let block_exponent = params.codeblock_size.ilog2() as u8;
    let mut options = Options {
        levels: params.num_resolutions - 1,
        block: (block_exponent, block_exponent),
        progression: progression(params.progression),
        threads: (params.threads_per_codec > 0).then_some(params.threads_per_codec as usize),
        guard_bits: params.num_guard_bits,
        // Bv2.1 requires a TLM marker in every codestream
        tlm: true,
        ..Options::default()
    };
    if let Some(profile) = &mut profile {
        if matches!(profile.family, Family::Cinema2k | Family::Cinema4k) {
            let whole_rate = frames_per_second.round() as u32;
            let frame_bytes = max_bytes.unwrap_or(crate::j2k::dci_codestream_byte_cap(whole_rate));
            max_bytes = Some(frame_bytes);
            profile.cinema_limits = Some(CinemaLimits {
                frame_bytes,
                component_bytes: DCI_COMPONENT_BYTES_PER_SECOND / u64::from(whole_rate.max(1)),
            });
        } else {
            profile.fps = Some(frames_per_second);
        }
        let shell = Image {
            components: component_sizes
                .iter()
                .map(|&(width, height)| Component {
                    width,
                    height,
                    precision,
                    signed: false,
                    data: Vec::new(),
                })
                .collect(),
        };
        profile.apply(&mut options, &shell);
        if profile.family == Family::Cinema4k {
            options.guard_bits = CINEMA_4K_GUARD_BITS;
        }
    }
    options.reversible = !params.irreversible;
    options.mct = Some(params.mct);
    options.layers = vec![layer];
    options.max_bytes = max_bytes;
    options.rate_tolerance = UNUSED_TARGET_FRACTION;
    Ok((profile, options))
}

fn codestream_profile(rsiz: u16, irreversible: bool) -> Result<Option<Profile>, String> {
    if rsiz == 0 {
        return Ok(None);
    }
    let mut profile = Profile::from_rsiz(rsiz)
        .ok_or_else(|| format!("RSIZ {rsiz:#06x} names no JPEG 2000 profile"))?;
    if !irreversible {
        profile.family = match profile.family {
            Family::Imf2k => Family::Imf2kReversible,
            Family::Imf4k => Family::Imf4kReversible,
            Family::Imf8k => Family::Imf8kReversible,
            family => family,
        };
    }
    Ok(Some(profile))
}

fn progression(order: ProgressionOrder) -> Progression {
    match order {
        ProgressionOrder::Lrcp => Progression::Lrcp,
        ProgressionOrder::Rlcp => Progression::Rlcp,
        ProgressionOrder::Rpcl => Progression::Rpcl,
        ProgressionOrder::Pcrl => Progression::Pcrl,
        ProgressionOrder::Cprl => Progression::Cprl,
    }
}

pub(super) type PixelConversion<'a> = dyn Fn([i32; 3]) -> [i32; 3] + 'a;

pub(super) fn rgb_conversion(
    frame: &RawFrame,
    precision: u8,
    bits_to_drop: u8,
) -> Result<impl Fn([i32; 3]) -> [i32; 3] + use<>, String> {
    let Some(shift) = frame.precision().checked_sub(precision) else {
        return Err(format!(
            "the codestream is {precision}-bit and the frame is only {}-bit",
            frame.precision()
        ));
    };
    // an IMF frame's dropped bits are truncated, a cinema frame's are rounded
    let half = if shift > bits_to_drop {
        1i32 << (shift - 1)
    } else {
        0
    };
    let highest = (1i32 << precision) - 1;
    Ok(move |pixel: [i32; 3]| pixel.map(|sample| ((sample + half) >> shift).min(highest)))
}

pub(super) fn xyz_conversion(
    frame: &RawFrame,
    precision: u8,
    gamma: f32,
) -> Result<impl Fn([i32; 3]) -> [i32; 3] + use<>, String> {
    let transform = xyz_transform(gamma)?;
    let source_maximum = (1u32 << frame.precision()) - 1;
    let to_sixteen_bits = move |sample: i32| {
        ((sample as u32 * SIXTEEN_BIT_MAXIMUM + source_maximum / 2) / source_maximum) as u16
    };
    let highest = ((1u32 << precision) - 1) as u16;
    Ok(move |pixel: [i32; 3]| {
        transform
            .pixel(pixel.map(to_sixteen_bits), highest)
            .map(i32::from)
    })
}

fn xyz_transform(gamma: f32) -> Result<&'static DcdmTransform, String> {
    static REC709: OnceLock<Result<DcdmTransform, String>> = OnceLock::new();
    static REC1886: OnceLock<Result<DcdmTransform, String>> = OnceLock::new();
    [
        (ColourSpace::Rec709, &REC709),
        (ColourSpace::Rec1886, &REC1886),
    ]
    .into_iter()
    .find(|(space, _)| space.compressor_xyz_source_gamma() == Some(gamma))
    .ok_or_else(|| format!("no X'Y'Z' transform linearises with gamma {gamma}"))
    .and_then(|(space, transform)| {
        transform
            .get_or_init(|| DcdmTransform::to_xyz(space))
            .as_ref()
            .map_err(String::clone)
    })
}

fn planar_samples(frame: &RawFrame, convert: &PixelConversion) -> Result<[Vec<i32>; 3], String> {
    let samples = frame.width() as usize * frame.height() as usize;
    let mut planes: [Vec<i32>; 3] = std::array::from_fn(|_| Vec::with_capacity(samples));
    each_pixel(frame, |pixel| {
        for (plane, sample) in planes.iter_mut().zip(convert(pixel)) {
            plane.push(sample);
        }
    })?;
    Ok(planes)
}

pub(super) fn interleaved_samples(
    frame: &RawFrame,
    convert: &PixelConversion,
) -> Result<Vec<u8>, String> {
    let samples = frame.width() as usize * frame.height() as usize * 3;
    let mut bytes = Vec::with_capacity(samples * 2);
    each_pixel(frame, |pixel| {
        for sample in convert(pixel) {
            bytes.extend((sample as u16).to_le_bytes());
        }
    })?;
    Ok(bytes)
}

fn each_pixel(frame: &RawFrame, mut visit: impl FnMut([i32; 3])) -> Result<(), String> {
    let expected = frame.width() as usize * frame.height() as usize;
    let pixels = match frame {
        RawFrame::Planar { components, .. } => components.iter().map(Vec::len).min().unwrap_or(0),
        RawFrame::Packed { data, .. } => data.len() / 6,
        RawFrame::PlanarYuv { format, .. } => {
            return Err(format!(
                "a {} frame is the GPU plugin's to convert and this compressor takes RGB",
                format.pixel_format.ffmpeg_name()
            ));
        }
    };
    if pixels != expected {
        return Err(format!(
            "the frame has {pixels} pixels, not the {expected} its size needs"
        ));
    }
    match frame {
        RawFrame::Planar { components, .. } => {
            let [red, green, blue] = components;
            for ((&red, &green), &blue) in red.iter().zip(green).zip(blue) {
                visit([red, green, blue]);
            }
        }
        RawFrame::Packed { data, order, .. } => {
            let sample = |bytes: [u8; 2]| match order {
                SampleOrder::Big => i32::from(u16::from_be_bytes(bytes)),
                SampleOrder::Little => i32::from(u16::from_le_bytes(bytes)),
            };
            for pixel in data.as_chunks::<6>().0 {
                let [r0, r1, g0, g1, b0, b1] = *pixel;
                visit([sample([r0, r1]), sample([g0, g1]), sample([b0, b1])]);
            }
        }
        RawFrame::PlanarYuv { .. } => unreachable!("refused above"),
    }
    Ok(())
}
