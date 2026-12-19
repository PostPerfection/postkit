use crate::ffmpeg_input::FfmpegInput;
use crate::filter_path::filter_option_path;
use crate::grok_encoder::SampleOrder;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Colour space identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ColourSpace {
    /// Rec. 709 primaries, linearised with gamma 2.2 like libdcp's rec709_to_xyz
    Rec709,
    // Rec. 709 primaries graded on a BT.1886 display, linearised with gamma 2.4
    Rec1886,
    /// DCI-P3
    P3,
    /// P3 primaries with the D65 white, the space an App 2E picture is mastered in
    P3D65,
    /// CIE XYZ (digital cinema)
    Xyz,
    /// Rec. 2020
    Rec2020,
    /// ACES (AP0)
    Aces,
    /// ACEScg (AP1)
    AcesCg,
    /// Alexa LogC
    LogC,
}

/// The colour space a name written on a command line means, or None when it
/// names none of them. Every spelling either wizard has ever taken is here, so
/// a name accepted by one is accepted by both.
pub fn parse_colour_space(name: &str) -> Option<ColourSpace> {
    match name.trim().to_lowercase().as_str() {
        "rec709" | "bt709" => Some(ColourSpace::Rec709),
        "rec1886" | "bt1886" => Some(ColourSpace::Rec1886),
        "p3" | "dcip3" | "dci-p3" => Some(ColourSpace::P3),
        "p3d65" | "p3-d65" | "displayp3" => Some(ColourSpace::P3D65),
        "xyz" | "ciexyz" => Some(ColourSpace::Xyz),
        "rec2020" | "bt2020" | "2020" => Some(ColourSpace::Rec2020),
        "aces" | "ap0" => Some(ColourSpace::Aces),
        "acescg" | "ap1" => Some(ColourSpace::AcesCg),
        "logc" | "arrilogc" | "alexa" => Some(ColourSpace::LogC),
        _ => None,
    }
}

impl ColourSpace {
    pub fn compressor_xyz_source_gamma(self) -> Option<f32> {
        // grok's own X'Y'Z' transform has the Rec.709 matrix only
        match self {
            ColourSpace::Rec709 => Some(REC709_GAMMA),
            ColourSpace::Rec1886 => Some(BT1886_GAMMA),
            ColourSpace::P3
            | ColourSpace::P3D65
            | ColourSpace::Xyz
            | ColourSpace::Rec2020
            | ColourSpace::Aces
            | ColourSpace::AcesCg
            | ColourSpace::LogC => None,
        }
    }
}

/// Colour conversion options.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ColourConvertOptions {
    pub input: PathBuf,
    pub output: PathBuf,
    pub source_space: ColourSpace,
    pub target_space: ColourSpace,
    /// Optional 3D LUT path for custom transform
    pub lut_path: Option<PathBuf>,
}

/// Convert colour space of an image or sequence using ffmpeg.
///
/// ffmpeg's `colorspace` filter only models the video primaries/transfer sets:
/// Rec.709, DCI-P3 and Rec.2020. XYZ (DCDM), ACES, ACEScg and LogC are not
/// expressible there, so mapping them to bt709 gave silently wrong colour. Those
/// spaces now require a 3D LUT (`lut_path`); without one the conversion is
/// rejected. For the Rec.709 to DCI X'Y'Z' transform use `rgb_to_xyz_inplace` /
/// the `dcdm` module, which implement it correctly.
pub fn convert_colour(opts: &ColourConvertOptions) -> std::io::Result<()> {
    convert_colour_input(
        &FfmpegInput::File(opts.input.clone()),
        &opts.output,
        opts.source_space,
        opts.target_space,
        opts.lut_path.as_deref(),
    )
}

pub fn convert_colour_over_black(opts: &ColourConvertOptions) -> std::io::Result<()> {
    let filter = colour_filter(
        opts.source_space,
        opts.target_space,
        opts.lut_path.as_deref(),
    )?;
    let filter = if crate::probe::probe_pixel_format(&opts.input).has_alpha() {
        format!("{},{filter}", crate::encode::SIXTEEN_BIT_OVER_BLACK_FILTER)
    } else {
        filter
    };
    run_colour_conversion(
        &FfmpegInput::File(opts.input.clone()),
        &opts.output,
        &filter,
    )
}

pub fn convert_colour_input(
    input: &FfmpegInput,
    output: &Path,
    source_space: ColourSpace,
    target_space: ColourSpace,
    lut_path: Option<&Path>,
) -> std::io::Result<()> {
    let filter = colour_filter(source_space, target_space, lut_path)?;
    run_colour_conversion(input, output, &filter)
}

fn colour_filter(
    source_space: ColourSpace,
    target_space: ColourSpace,
    lut_path: Option<&Path>,
) -> std::io::Result<String> {
    // If a custom LUT is provided, use it for any pair of spaces.
    if let Some(lut) = lut_path {
        return Ok(format!("lut3d={}", filter_option_path(lut)));
    }
    // No LUT: only spaces the colorspace filter models are honest here.
    let (colorspace, primaries, trc) =
        ffmpeg_color_params(target_space).ok_or_else(|| unsupported_err(target_space))?;
    let (in_colorspace, in_primaries, in_trc) =
        ffmpeg_color_params(source_space).ok_or_else(|| unsupported_err(source_space))?;
    Ok(format!(
        "colorspace=all={colorspace}:iall={in_colorspace}:iprimaries={in_primaries}:itrc={in_trc}:primaries={primaries}:trc={trc}"
    ))
}

fn run_colour_conversion(input: &FfmpegInput, output: &Path, filter: &str) -> std::io::Result<()> {
    let mut cmd = std::process::Command::new("ffmpeg");
    cmd.arg("-y").args(input.arguments());
    cmd.arg("-vf").arg(filter);
    cmd.arg(output);

    let converted = cmd.output()?;
    if !converted.status.success() {
        let stderr = String::from_utf8_lossy(&converted.stderr);
        return Err(std::io::Error::other(format!(
            "ffmpeg colour conversion failed: {stderr}"
        )));
    }
    Ok(())
}

fn unsupported_err(cs: ColourSpace) -> std::io::Error {
    std::io::Error::other(format!(
        "{cs:?} has no ffmpeg colorspace model; supply a 3D LUT (lut_path), or use \
         the dcdm module for X'Y'Z'"
    ))
}

/// ffmpeg colorspace params (matrix, primaries, transfer) for the spaces the
/// filter can model, or None for spaces that need a LUT instead.
fn ffmpeg_color_params(cs: ColourSpace) -> Option<(&'static str, &'static str, &'static str)> {
    match cs {
        ColourSpace::Rec709 => Some(("bt709", "bt709", "bt709")),
        ColourSpace::P3 => Some(("bt709", "smpte431", "bt709")),
        ColourSpace::P3D65 => Some(("bt709", "smpte432", "bt709")),
        ColourSpace::Rec2020 => Some(("bt2020ncl", "bt2020", "bt2020-10")),
        // ffmpeg's colorspace filter has no pure 2.4 gamma transfer
        ColourSpace::Rec1886
        | ColourSpace::Xyz
        | ColourSpace::Aces
        | ColourSpace::AcesCg
        | ColourSpace::LogC => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every spelling either front end takes lands on the same space, whichever
    /// front end it was written for.
    #[test]
    fn every_name_a_front_end_takes_parses() {
        for (name, space) in [
            ("rec709", ColourSpace::Rec709),
            ("BT709", ColourSpace::Rec709),
            ("dcip3", ColourSpace::P3),
            ("dci-p3", ColourSpace::P3),
            ("p3d65", ColourSpace::P3D65),
            ("P3-D65", ColourSpace::P3D65),
            ("displayp3", ColourSpace::P3D65),
            ("ciexyz", ColourSpace::Xyz),
            ("2020", ColourSpace::Rec2020),
            ("bt2020", ColourSpace::Rec2020),
            ("ap0", ColourSpace::Aces),
            ("ap1", ColourSpace::AcesCg),
            ("alexa", ColourSpace::LogC),
            (" arrilogc ", ColourSpace::LogC),
        ] {
            assert_eq!(parse_colour_space(name), Some(space), "{name}");
        }
        assert_eq!(parse_colour_space("srgb"), None);
        assert_eq!(parse_colour_space(""), None);
    }

    #[test]
    fn a_windows_clut_path_is_escaped_for_the_filter_graph() {
        let arg = format!(
            "lut3d={}",
            filter_option_path(std::path::Path::new(
                "C:\\Users\\r\\AppData\\Local\\Temp\\swap.cube"
            ))
        );
        assert_eq!(arg, "lut3d=C\\\\:/Users/r/AppData/Local/Temp/swap.cube");
        assert!(!arg.contains("\\U"), "a bare backslash survived: {arg}");
    }

    #[test]
    fn test_ffmpeg_color_params() {
        let (cs, p, t) = ffmpeg_color_params(ColourSpace::Rec709).unwrap();
        assert_eq!(cs, "bt709");
        assert_eq!(p, "bt709");
        assert_eq!(t, "bt709");
    }

    #[test]
    fn wide_gamut_and_log_spaces_have_no_ffmpeg_model() {
        for cs in [
            ColourSpace::Xyz,
            ColourSpace::Aces,
            ColourSpace::AcesCg,
            ColourSpace::LogC,
        ] {
            assert!(ffmpeg_color_params(cs).is_none(), "{cs:?} must need a LUT");
        }
    }

    #[test]
    fn convert_rejects_unsupported_space_without_lut() {
        let opts = ColourConvertOptions {
            input: "in.tif".into(),
            output: "out.tif".into(),
            source_space: ColourSpace::Rec709,
            target_space: ColourSpace::Aces,
            lut_path: None,
        };
        let err = convert_colour(&opts).unwrap_err();
        assert!(err.to_string().contains("LUT"), "{err}");
    }
}

// ─── In-memory RGB → X'Y'Z' transform for DCI ─────────────────────────────

/// ARRI ALEXA Log C (LogC3) decode parameters for EI 800, relative scene
/// exposure, from "ALEXA Log C Curve - Usage in VFX" (Brendel, rev 2017-03-09).
const LOGC3_EI800_CUT: f32 = 0.010_591;
const LOGC3_EI800_A: f32 = 5.555_556;
const LOGC3_EI800_B: f32 = 0.052_272;
const LOGC3_EI800_C: f32 = 0.247_190;
const LOGC3_EI800_D: f32 = 0.385_537;
const LOGC3_EI800_E: f32 = 5.367_655;
const LOGC3_EI800_F: f32 = 0.092_809;

/// How a source's normalised code values become linear light.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Linearisation {
    Gamma(f32),
    /// ARRI LogC3 at EI 800. It reaches well past 1.0 scene linear, and
    /// everything above that clips to white in the DCDM encode's clamp.
    LogC3,
}

impl Linearisation {
    fn to_linear(self, code: f32) -> f32 {
        match self {
            Self::Gamma(gamma) => code.powf(gamma),
            Self::LogC3 => {
                if code > LOGC3_EI800_E * LOGC3_EI800_CUT + LOGC3_EI800_F {
                    (10.0f32.powf((code - LOGC3_EI800_D) / LOGC3_EI800_C) - LOGC3_EI800_B)
                        / LOGC3_EI800_A
                } else {
                    (code - LOGC3_EI800_F) / LOGC3_EI800_E
                }
            }
        }
    }
}

/// SMPTE RP 431-2 P3 primaries, red, green then blue as CIE xy.
const P3_PRIMARIES: [[f64; 2]; 3] = [[0.680, 0.320], [0.265, 0.690], [0.150, 0.060]];
/// D65 as CIE xy.
const D65_CHROMATICITY: [f64; 2] = [0.3127, 0.3290];

fn rgb_to_xyz_matrix(primaries: [[f64; 2]; 3], white: [f64; 2]) -> [[f32; 3]; 3] {
    rgb_to_xyz_matrix_f64(primaries, white).map(|row| row.map(|value| value as f32))
}

fn rgb_to_xyz_matrix_f64(primaries: [[f64; 2]; 3], white: [f64; 2]) -> [[f64; 3]; 3] {
    let tristimulus = |chromaticity: [f64; 2]| {
        let [x, y] = chromaticity;
        [x / y, 1.0, (1.0 - x - y) / y]
    };
    let mut columns = [[0.0f64; 3]; 3];
    for (index, primary) in primaries.iter().enumerate() {
        let xyz = tristimulus(*primary);
        for (row, value) in columns.iter_mut().zip(xyz) {
            row[index] = value;
        }
    }
    let white_xyz = tristimulus(white);
    let to_primary_weights = inverse_matrix(&columns);
    let weights = to_primary_weights
        .map(|row| row[0] * white_xyz[0] + row[1] * white_xyz[1] + row[2] * white_xyz[2]);
    let mut out = [[0.0f64; 3]; 3];
    for (row, source) in out.iter_mut().zip(columns) {
        for ((slot, value), weight) in row.iter_mut().zip(source).zip(weights) {
            *slot = value * weight;
        }
    }
    out
}

/// Source colour space description for the DCDM transform: the linear RGB to
/// CIE XYZ matrix, the curve that linearises its code values, and the scale that
/// lands source white on the DCI reference white.
pub(crate) struct SourceSpace {
    pub to_xyz: [[f32; 3]; 3],
    pub linearisation: Linearisation,
    pub scale: f32,
}

// the sRGB/D65 matrix grok, libdcp and DCP-o-matic all use, so their X'Y'Z' and ours agree code for code
const REC709_TO_XYZ: [[f32; 3]; 3] = [
    [0.412_456_4, 0.357_576_1, 0.180_437_5],
    [0.212_672_9, 0.715_152_2, 0.072_175],
    [0.019_333_9, 0.119_192, 0.950_304_1],
];

/// Resolve a source colour space to its matrix, linearisation and DCI scale.
///
/// The scene-referred spaces are refused: no 3x3 matrix reaches X'Y'Z' from
/// them, and approximating one silently would be wrong colour.
pub(crate) fn source_space(space: ColourSpace) -> Result<SourceSpace, String> {
    let dci_scale = DCI_REFERENCE_WHITE / DCI_PEAK_LUMINANCE;
    let resolved = match space {
        ColourSpace::Rec709 => SourceSpace {
            to_xyz: REC709_TO_XYZ,
            // libdcp's rec709_to_xyz, DCP-o-matic's Rec. 709 preset and grok all use 2.2
            linearisation: Linearisation::Gamma(REC709_GAMMA),
            scale: dci_scale,
        },
        ColourSpace::Rec1886 => SourceSpace {
            to_xyz: REC709_TO_XYZ,
            linearisation: Linearisation::Gamma(BT1886_GAMMA),
            scale: dci_scale,
        },
        ColourSpace::P3 => SourceSpace {
            to_xyz: [
                [0.445_169_8, 0.277_134_4, 0.172_282_7],
                [0.209_491_7, 0.721_595_2, 0.068_913_1],
                [0.0, 0.047_060_6, 0.907_378_4],
            ],
            linearisation: Linearisation::Gamma(DCDM_GAMMA),
            scale: dci_scale,
        },
        ColourSpace::P3D65 => SourceSpace {
            to_xyz: rgb_to_xyz_matrix(P3_PRIMARIES, D65_CHROMATICITY),
            linearisation: Linearisation::Gamma(REC709_GAMMA),
            scale: dci_scale,
        },
        ColourSpace::Rec2020 => SourceSpace {
            to_xyz: [
                [0.636_958, 0.144_616_9, 0.168_881],
                [0.262_700_2, 0.677_998_1, 0.059_301_7],
                [0.0, 0.028_072_7, 1.060_985_1],
            ],
            linearisation: Linearisation::Gamma(2.4),
            scale: dci_scale,
        },
        // already X'Y'Z': decode and requantise, the luminance scaling is baked in
        ColourSpace::Xyz => SourceSpace {
            to_xyz: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            linearisation: Linearisation::Gamma(DCDM_GAMMA),
            scale: 1.0,
        },
        // ALEXA Wide Gamut RGB with D65 white, from the same ARRI document as the
        // LogC3 decode. Scene linear above 1.0 clips to white, no tone mapping.
        ColourSpace::LogC => SourceSpace {
            to_xyz: [
                [0.638_008, 0.214_704, 0.097_744],
                [0.291_954, 0.823_841, -0.115_795],
                [0.002_798, -0.067_034, 1.153_294],
            ],
            linearisation: Linearisation::LogC3,
            scale: dci_scale,
        },
        ColourSpace::Aces | ColourSpace::AcesCg => {
            return Err(format!(
                "{space:?} is scene-referred: no 3x3 matrix reaches X'Y'Z' from it, \
                 so it needs a 3D LUT that lands on one of rec709, p3, rec2020 or xyz"
            ));
        }
    };
    Ok(resolved)
}

/// The DCDM encode transform for one source colour space, built once and applied
/// to every frame of a run.
///
/// Per pixel: linearise the source's code values with its own curve (a gamma, or
/// the LogC3 decode), matrix them into the output space, scale to the DCI
/// reference white, then re-encode with the 2.6 gamma SMPTE 428-1 stores. For
/// Rec.709 this is the transform grok applies itself and libdcp/DoM's
/// `rgb_xyz.cc` agrees with.
pub struct DcdmTransform {
    space: ColourSpace,
    /// linear source RGB to the output space (X'Y'Z' or P3-D65 linear RGB)
    matrix: [[f32; 3]; 3],
    /// linear scale applied to the matrix output
    scale: f32,
    /// 16-bit source code value to linear light
    linear: Vec<f32>,
}

impl std::fmt::Debug for DcdmTransform {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DcdmTransform")
            .field("space", &self.space)
            .finish()
    }
}

impl DcdmTransform {
    /// Transform from `space` to DCI X'Y'Z'.
    pub fn to_xyz(space: ColourSpace) -> Result<Self, String> {
        let resolved = source_space(space)?;
        Ok(Self::new(
            space,
            resolved.to_xyz,
            resolved.linearisation,
            resolved.scale,
        ))
    }

    pub(crate) fn new(
        space: ColourSpace,
        matrix: [[f32; 3]; 3],
        linearisation: Linearisation,
        scale: f32,
    ) -> Self {
        Self {
            space,
            matrix,
            scale,
            linear: (0..=u16::MAX)
                .map(|v| linearisation.to_linear(v as f32 / 65535.0))
                .collect(),
        }
    }

    /// One pixel of 16-bit source code values to output code values, quantised
    /// to `max_code` (4095 for 12-bit DCDM, 65535 for 16-bit).
    pub fn pixel(&self, rgb: [u16; 3], max_code: u16) -> [u16; 3] {
        transformed_pixel(
            &self.linear,
            &self.matrix,
            self.scale,
            DCDM_GAMMA,
            rgb,
            max_code,
        )
    }

    /// Convert one rgb48le frame into `out`, three code values per pixel.
    pub fn frame_rgb48le(&self, rgb: &[u8], max_code: u16, out: &mut [u16]) {
        map_rgb48le_into(rgb, out, |codes| self.pixel(codes, max_code));
    }

    /// Convert one packed rgb48 frame in place, to 16-bit code values in the
    /// same layout and byte order. This is ffmpeg's rawvideo format and what the
    /// J2K encoder reads.
    pub fn frame_rgb48_inplace(&self, buf: &mut [u8], order: SampleOrder) {
        map_rgb48_inplace(buf, order, |rgb| self.pixel(rgb, u16::MAX));
    }
}

fn transformed_pixel(
    linear: &[f32],
    matrix: &[[f32; 3]; 3],
    scale: f32,
    output_gamma: f32,
    rgb: [u16; 3],
    max_code: u16,
) -> [u16; 3] {
    let source = [
        linear[rgb[0] as usize],
        linear[rgb[1] as usize],
        linear[rgb[2] as usize],
    ];
    let inverse_gamma = 1.0 / output_gamma;
    let max = max_code as f32;
    let mut out = [0u16; 3];
    for (row, slot) in matrix.iter().zip(out.iter_mut()) {
        let value = (row[0] * source[0] + row[1] * source[1] + row[2] * source[2]) * scale;
        *slot = (value.clamp(0.0, 1.0).powf(inverse_gamma) * max).round() as u16;
    }
    out
}

fn map_rgb48le_into(rgb: &[u8], out: &mut [u16], mut pixel: impl FnMut([u16; 3]) -> [u16; 3]) {
    for (px, codes) in rgb
        .as_chunks::<6>()
        .0
        .iter()
        .zip(out.as_chunks_mut::<3>().0)
    {
        codes.copy_from_slice(&pixel([
            u16::from_le_bytes([px[0], px[1]]),
            u16::from_le_bytes([px[2], px[3]]),
            u16::from_le_bytes([px[4], px[5]]),
        ]));
    }
}

fn map_rgb48_inplace(
    buf: &mut [u8],
    order: SampleOrder,
    mut pixel: impl FnMut([u16; 3]) -> [u16; 3],
) {
    for px in buf.as_chunks_mut::<6>().0 {
        let read = |bytes: [u8; 2]| match order {
            SampleOrder::Big => u16::from_be_bytes(bytes),
            SampleOrder::Little => u16::from_le_bytes(bytes),
        };
        let codes = pixel([
            read([px[0], px[1]]),
            read([px[2], px[3]]),
            read([px[4], px[5]]),
        ]);
        for (i, code) in codes.iter().enumerate() {
            let bytes = match order {
                SampleOrder::Big => code.to_be_bytes(),
                SampleOrder::Little => code.to_le_bytes(),
            };
            px[i * 2] = bytes[0];
            px[i * 2 + 1] = bytes[1];
        }
    }
}

pub struct Rec709Transform {
    space: ColourSpace,
    matrix: [[f32; 3]; 3],
    linear: Vec<f32>,
}

impl std::fmt::Debug for Rec709Transform {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Rec709Transform")
            .field("space", &self.space)
            .finish()
    }
}

impl Rec709Transform {
    pub fn from_space(space: ColourSpace) -> Result<Self, String> {
        if space == ColourSpace::Xyz {
            return Err(
                "an X'Y'Z' source is DCI picture, not RGB, so it has no place in an App 2E picture"
                    .to_string(),
            );
        }
        let source = source_space(space)?;
        let rec709 = source_space(ColourSpace::Rec709).expect("Rec.709 has a matrix");
        Ok(Self {
            space,
            matrix: linear_rgb_to_rec709(&rec709.to_xyz, &source.to_xyz),
            linear: (0..=u16::MAX)
                .map(|v| source.linearisation.to_linear(v as f32 / 65535.0))
                .collect(),
        })
    }

    pub fn pixel(&self, rgb: [u16; 3], max_code: u16) -> [u16; 3] {
        transformed_pixel(&self.linear, &self.matrix, 1.0, REC709_GAMMA, rgb, max_code)
    }

    pub fn frame_rgb48_inplace(&self, buf: &mut [u8], order: SampleOrder) {
        map_rgb48_inplace(buf, order, |rgb| self.pixel(rgb, u16::MAX));
    }
}

// f64, because an f32 identity sits 1e-7 off the diagonal and the encode gamma
// lifts that leak into a dark channel to several code values
pub(crate) fn linear_rgb_to_rec709(
    rec709_to_xyz: &[[f32; 3]; 3],
    source_to_xyz: &[[f32; 3]; 3],
) -> [[f32; 3]; 3] {
    let xyz_to_rec709 = inverse_matrix(&as_f64(rec709_to_xyz));
    let source = as_f64(source_to_xyz);
    let mut out = [[0.0f32; 3]; 3];
    for (row, slots) in out.iter_mut().enumerate() {
        for (column, slot) in slots.iter_mut().enumerate() {
            *slot = (0..3)
                .map(|inner| xyz_to_rec709[row][inner] * source[inner][column])
                .sum::<f64>() as f32;
        }
    }
    out
}

fn as_f64(m: &[[f32; 3]; 3]) -> [[f64; 3]; 3] {
    m.map(|row| row.map(f64::from))
}

fn inverse_matrix(m: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let adjugate = [
        [
            m[1][1] * m[2][2] - m[1][2] * m[2][1],
            m[0][2] * m[2][1] - m[0][1] * m[2][2],
            m[0][1] * m[1][2] - m[0][2] * m[1][1],
        ],
        [
            m[1][2] * m[2][0] - m[1][0] * m[2][2],
            m[0][0] * m[2][2] - m[0][2] * m[2][0],
            m[0][2] * m[1][0] - m[0][0] * m[1][2],
        ],
        [
            m[1][0] * m[2][1] - m[1][1] * m[2][0],
            m[0][1] * m[2][0] - m[0][0] * m[2][1],
            m[0][0] * m[1][1] - m[0][1] * m[1][0],
        ],
    ];
    let determinant =
        m[0][0] * adjugate[0][0] + m[0][1] * adjugate[1][0] + m[0][2] * adjugate[2][0];
    adjugate.map(|row| row.map(|value| value / determinant))
}

// ─── HDR source → DCI HDR Addendum X"Y"Z" ─────────────────────────────────

const PQ_M1: f64 = 2610.0 / 16384.0;
const PQ_M2: f64 = 2523.0 / 4096.0 * 128.0;
const PQ_C2: f64 = 2413.0 / 4096.0 * 32.0;
const PQ_C3: f64 = 2392.0 / 4096.0 * 32.0;
const PQ_C1: f64 = PQ_C3 - PQ_C2 + 1.0;
const PQ_PEAK_NITS: f64 = 10_000.0;

// not the volume's 300 limit: 299.6 is what the addendum's reference codes decode to
const DCI_HDR_REFERENCE_WHITE_NITS: f64 = 299.6;
const DCI_HDR_MINIMUM_BLACK_NITS: f64 = 0.005;

const HLG_A: f64 = 0.178_832_77;
const HLG_B: f64 = 0.284_668_92;
const HLG_C: f64 = 0.559_910_73;
const HLG_OETF_BREAKPOINT: f64 = 0.5;
const HLG_LINEAR_SCALE: f64 = 12.0;
const HLG_TOE_DIVISOR: f64 = 3.0;
const HLG_LUMINANCE_WEIGHTS: [f64; 3] = [0.2627, 0.6780, 0.0593];
const HLG_NOMINAL_PEAK_NITS: f64 = 1000.0;
const HLG_GAMMA_AT_NOMINAL_PEAK: f64 = 1.2;
const HLG_GAMMA_PER_DECADE_OF_PEAK: f64 = 0.42;

const BT2020_PRIMARIES: [[f64; 2]; 3] = [[0.708, 0.292], [0.170, 0.797], [0.131, 0.046]];

const BT2390_KNEE_SLOPE: f64 = 1.5;
const BT2390_KNEE_OFFSET: f64 = 0.5;

pub(crate) fn pq_signal_from_nits(nits: f64) -> f64 {
    let ratio = (nits / PQ_PEAK_NITS).max(0.0).powf(PQ_M1);
    ((PQ_C1 + PQ_C2 * ratio) / (1.0 + PQ_C3 * ratio)).powf(PQ_M2)
}

pub(crate) fn nits_from_pq_signal(signal: f64) -> f64 {
    let encoded = signal.max(0.0).powf(1.0 / PQ_M2);
    ((encoded - PQ_C1).max(0.0) / (PQ_C2 - PQ_C3 * encoded)).powf(1.0 / PQ_M1) * PQ_PEAK_NITS
}

fn pq_code_from_nits(nits: f64, max_code: u16) -> u16 {
    (0.5 + f64::from(max_code) * pq_signal_from_nits(nits)).floor() as u16
}

const NEARBY_CODE_FLOAT_BITS_DROPPED: u32 = 12;
// 2^-20 cd/m², far under the first 16-bit code
const NEARBY_CODE_LOWEST_NITS: f32 = 1.0 / 1_048_576.0;
const PQ_CODE_SEARCH_CEILING_NITS: f64 = 2.0 * PQ_PEAK_NITS;

// the two powf a channel in pq_code_from_nits are most of a 16-bit frame's conversion time
struct SixteenBitPqCodes {
    lowest_nits_of_code: Vec<f64>,
    // the code at the low edge of each run of f32 values sharing their high bits
    nearby_code: Vec<u16>,
    first_nearby_bin: usize,
}

impl SixteenBitPqCodes {
    fn new() -> Self {
        let mut lowest_nits_of_code = vec![f64::NEG_INFINITY];
        let mut below = 0.0f64;
        for code in 1..=u16::MAX {
            let mut at_or_above = PQ_CODE_SEARCH_CEILING_NITS;
            loop {
                let middle = below + (at_or_above - below) / 2.0;
                if middle <= below || middle >= at_or_above {
                    break;
                }
                if pq_code_from_nits(middle, u16::MAX) >= code {
                    at_or_above = middle;
                } else {
                    below = middle;
                }
            }
            lowest_nits_of_code.push(at_or_above);
            below = at_or_above;
        }

        let bin = |nits: f32| (nits.to_bits() >> NEARBY_CODE_FLOAT_BITS_DROPPED) as usize;
        let first_nearby_bin = bin(NEARBY_CODE_LOWEST_NITS);
        let nearby_code = (first_nearby_bin..=bin(PQ_PEAK_NITS as f32))
            .map(|bin| {
                let low_edge = f32::from_bits((bin as u32) << NEARBY_CODE_FLOAT_BITS_DROPPED);
                pq_code_from_nits(f64::from(low_edge), u16::MAX)
            })
            .collect();
        Self {
            lowest_nits_of_code,
            nearby_code,
            first_nearby_bin,
        }
    }

    fn code(&self, nits: f64) -> u16 {
        let bin = ((nits as f32).to_bits() >> NEARBY_CODE_FLOAT_BITS_DROPPED) as usize;
        let nearby = bin
            .checked_sub(self.first_nearby_bin)
            .and_then(|index| self.nearby_code.get(index));
        let Some(&nearby) = nearby else {
            return self
                .lowest_nits_of_code
                .partition_point(|lowest| *lowest <= nits)
                .saturating_sub(1) as u16;
        };
        let mut code = usize::from(nearby);
        while self.lowest_nits_of_code[code] > nits {
            code -= 1;
        }
        while code < usize::from(u16::MAX) && self.lowest_nits_of_code[code + 1] <= nits {
            code += 1;
        }
        code as u16
    }
}

static SIXTEEN_BIT_PQ_CODES: std::sync::LazyLock<SixteenBitPqCodes> =
    std::sync::LazyLock::new(SixteenBitPqCodes::new);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HdrSource {
    Hdr10,
    Hlg,
    PqP3D65,
}

impl HdrSource {
    // also the nominal hlg peak bt.2100's system gamma of 1.2 belongs to
    pub const DEFAULT_PEAK_NITS: f32 = 1000.0;

    pub fn parse(name: &str) -> Option<Self> {
        match name.trim().to_lowercase().as_str() {
            "hdr10" | "pq-bt2020" => Some(Self::Hdr10),
            "hlg" | "hlg-bt2020" => Some(Self::Hlg),
            "pq-p3d65" => Some(Self::PqP3D65),
            _ => None,
        }
    }

    fn primaries(self) -> [[f64; 2]; 3] {
        match self {
            Self::Hdr10 | Self::Hlg => BT2020_PRIMARIES,
            Self::PqP3D65 => P3_PRIMARIES,
        }
    }

    // absolute cd/m² for pq, scene linear for hlg
    fn to_source_linear(self, signal: f64) -> f64 {
        match self {
            Self::Hdr10 | Self::PqP3D65 => nits_from_pq_signal(signal),
            Self::Hlg if signal <= HLG_OETF_BREAKPOINT => signal * signal / HLG_TOE_DIVISOR,
            Self::Hlg => (((signal - HLG_C) / HLG_A).exp() + HLG_B) / HLG_LINEAR_SCALE,
        }
    }
}

pub struct HdrDcdmTransform {
    source: HdrSource,
    source_peak_nits: f64,
    hlg_system_gamma: f64,
    // 16-bit source code value to the source's own linear light
    linear: Vec<f32>,
    source_to_xyz: [[f64; 3]; 3],
    xyz_to_p3d65: [[f64; 3]; 3],
    p3d65_to_xyz: [[f64; 3]; 3],
    black_signal: f64,
    signal_range: f64,
    maximum_luminance: f64,
    knee_start: f64,
    knee_nits: f64,
}

impl std::fmt::Debug for HdrDcdmTransform {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HdrDcdmTransform")
            .field("source", &self.source)
            .field("source_peak_nits", &self.source_peak_nits)
            .finish()
    }
}

impl HdrDcdmTransform {
    pub fn new(source: HdrSource, source_peak_nits: f32) -> Result<Self, String> {
        let peak = f64::from(source_peak_nits);
        if !peak.is_finite() || peak <= DCI_HDR_MINIMUM_BLACK_NITS {
            return Err(format!(
                "an HDR source peak of {source_peak_nits} cd/m² is not a luminance to roll off \
                 from: it has to be above the DCI HDR colour volume's {DCI_HDR_MINIMUM_BLACK_NITS} \
                 cd/m² floor"
            ));
        }
        let black_signal = pq_signal_from_nits(DCI_HDR_MINIMUM_BLACK_NITS);
        let signal_range = pq_signal_from_nits(peak) - black_signal;
        let maximum_luminance =
            (pq_signal_from_nits(DCI_HDR_REFERENCE_WHITE_NITS) - black_signal) / signal_range;
        let knee_start = BT2390_KNEE_SLOPE * maximum_luminance - BT2390_KNEE_OFFSET;
        let p3d65_to_xyz = rgb_to_xyz_matrix_f64(P3_PRIMARIES, D65_CHROMATICITY);
        Ok(Self {
            source,
            source_peak_nits: peak,
            hlg_system_gamma: HLG_GAMMA_AT_NOMINAL_PEAK
                + HLG_GAMMA_PER_DECADE_OF_PEAK * (peak / HLG_NOMINAL_PEAK_NITS).log10(),
            linear: (0..=u16::MAX)
                .map(|code| source.to_source_linear(f64::from(code) / f64::from(u16::MAX)) as f32)
                .collect(),
            source_to_xyz: rgb_to_xyz_matrix_f64(source.primaries(), D65_CHROMATICITY),
            xyz_to_p3d65: inverse_matrix(&p3d65_to_xyz),
            p3d65_to_xyz,
            black_signal,
            signal_range,
            maximum_luminance,
            knee_start,
            knee_nits: nits_from_pq_signal(
                knee_start.clamp(0.0, 1.0) * signal_range + black_signal,
            ),
        })
    }

    // display light in cd/m², before anything is fitted into the volume
    pub(crate) fn display_linear(&self, rgb: [u16; 3]) -> [f64; 3] {
        let scene = rgb.map(|code| f64::from(self.linear[code as usize]));
        if self.source != HdrSource::Hlg {
            return scene;
        }
        let luminance: f64 = HLG_LUMINANCE_WEIGHTS
            .iter()
            .zip(scene)
            .map(|(weight, value)| weight * value)
            .sum();
        if luminance <= 0.0 {
            return [0.0; 3];
        }
        let gain = self.source_peak_nits * luminance.powf(self.hlg_system_gamma - 1.0);
        scene.map(|value| gain * value)
    }

    fn rolled_off_luminance(&self, nits: f64) -> f64 {
        let normalised =
            ((pq_signal_from_nits(nits) - self.black_signal) / self.signal_range).clamp(0.0, 1.0);
        let rolled = if self.knee_start >= 1.0 || normalised < self.knee_start {
            normalised
        } else {
            let along_the_knee = (normalised - self.knee_start) / (1.0 - self.knee_start);
            let squared = along_the_knee * along_the_knee;
            let cubed = squared * along_the_knee;
            (2.0 * cubed - 3.0 * squared + 1.0) * self.knee_start
                + (cubed - 2.0 * squared + along_the_knee) * (1.0 - self.knee_start)
                + (-2.0 * cubed + 3.0 * squared) * self.maximum_luminance
        };
        nits_from_pq_signal(rolled * self.signal_range + self.black_signal)
    }

    fn fitted_into_the_volume(&self, xyz: [f64; 3]) -> [f64; 3] {
        let luminance = xyz[1];
        let rolled = if luminance >= DCI_HDR_MINIMUM_BLACK_NITS && luminance <= self.knee_nits {
            xyz
        } else {
            let mapped = self.rolled_off_luminance(luminance);
            if luminance > 0.0 {
                xyz.map(|value| value * mapped / luminance)
            } else {
                multiply_matrix(&self.p3d65_to_xyz, [mapped; 3])
            }
        };
        let clipped = multiply_matrix(&self.xyz_to_p3d65, rolled)
            .map(|channel| channel.clamp(0.0, DCI_HDR_REFERENCE_WHITE_NITS));
        multiply_matrix(&self.p3d65_to_xyz, clipped)
    }

    pub fn pixel(&self, rgb: [u16; 3], max_code: u16) -> [u16; 3] {
        let xyz = multiply_matrix(&self.source_to_xyz, self.display_linear(rgb));
        let fitted = self.fitted_into_the_volume(xyz);
        if max_code == u16::MAX {
            return fitted.map(|value| SIXTEEN_BIT_PQ_CODES.code(value));
        }
        fitted.map(|value| pq_code_from_nits(value, max_code))
    }

    pub fn frame_rgb48le(&self, rgb: &[u8], max_code: u16, out: &mut [u16]) {
        map_rgb48le_into(
            rgb,
            out,
            reusing_a_repeated_pixel(|codes| self.pixel(codes, max_code)),
        );
    }

    pub fn frame_rgb48_inplace(&self, buf: &mut [u8], order: SampleOrder) {
        map_rgb48_inplace(
            buf,
            order,
            reusing_a_repeated_pixel(|rgb| self.pixel(rgb, u16::MAX)),
        );
    }
}

// a black frame is one pixel repeated, and the slowest one to convert
fn reusing_a_repeated_pixel(
    pixel: impl Fn([u16; 3]) -> [u16; 3],
) -> impl FnMut([u16; 3]) -> [u16; 3] {
    let mut previous: Option<([u16; 3], [u16; 3])> = None;
    move |rgb| match previous {
        Some((source, converted)) if source == rgb => converted,
        _ => {
            let converted = pixel(rgb);
            previous = Some((rgb, converted));
            converted
        }
    }
}

fn multiply_matrix(matrix: &[[f64; 3]; 3], vector: [f64; 3]) -> [f64; 3] {
    matrix.map(|row| row[0] * vector[0] + row[1] * vector[1] + row[2] * vector[2])
}

#[derive(Debug)]
pub enum FrameColourTransform {
    ToXyz(DcdmTransform),
    ToRec709(Rec709Transform),
    ToHdrXyz(Box<HdrDcdmTransform>),
}

impl FrameColourTransform {
    pub fn pixel(&self, rgb: [u16; 3], max_code: u16) -> [u16; 3] {
        match self {
            Self::ToXyz(transform) => transform.pixel(rgb, max_code),
            Self::ToRec709(transform) => transform.pixel(rgb, max_code),
            Self::ToHdrXyz(transform) => transform.pixel(rgb, max_code),
        }
    }

    pub fn frame_rgb48_inplace(&self, buf: &mut [u8], order: SampleOrder) {
        match self {
            Self::ToXyz(transform) => transform.frame_rgb48_inplace(buf, order),
            Self::ToRec709(transform) => transform.frame_rgb48_inplace(buf, order),
            Self::ToHdrXyz(transform) => transform.frame_rgb48_inplace(buf, order),
        }
    }
}

/// Transform a 16-bit big-endian Rec.709 RGB frame buffer to X'Y'Z' (DCI) in place.
///
/// Assumes `buf` contains pixels as [R_hi, R_lo, G_hi, G_lo, B_hi, B_lo, ...]
/// (rgb48be format from ffmpeg). Each sample is 16-bit unsigned big-endian.
///
/// Builds the transform per call, so a caller converting more than one frame
/// should hold a [`DcdmTransform`] instead.
pub fn rgb_to_xyz_inplace(buf: &mut [u8]) {
    DcdmTransform::to_xyz(ColourSpace::Rec709)
        .expect("Rec.709 has a matrix")
        .frame_rgb48_inplace(buf, SampleOrder::Big);
}

// ─── Display transform: DCI X'Y'Z' code values → sRGB ─────────────────────
//
// Inverse of the DCDM encode in `dcdm.rs`, for showing a real DCP picture
// (12-bit CIE X'Y'Z', 2.6 gamma per SMPTE 428-1) on an sRGB monitor. Pipeline:
//   code/4095 → ^2.6 (peak-relative linear XYZ)
//   × 52.37/48 (Y = 1 at the DCI reference white)
//   XYZ(D65) → linear sRGB
//   sRGB OETF → 8-bit.
//
// No illuminant adaptation, because a DCDM stores absolute XYZ and does not say
// what its neutral is. The encode side leaves a Rec.709 or P3-D65 master's
// neutral at D65, as libdcp and DCP-o-matic do, so adapting here would tint
// every DCP built from one. A picture graded against DCI white renders green,
// which is what it measures.

/// Rendering intent for the optional ICC display path.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RenderingIntent {
    #[default]
    RelativeColorimetric,
    AbsoluteColorimetric,
    Perceptual,
    Saturation,
}

/// DCDM encoding gamma (SMPTE 428-1), used in both directions.
const DCDM_GAMMA: f32 = 2.6;
/// Display-referred Rec.709 gamma, used in both directions.
pub const REC709_GAMMA: f32 = 2.2;
const BT1886_GAMMA: f32 = 2.4;
const MAX_CODE_12BIT: f32 = 4095.0;
/// SMPTE 428-1 peak luminance the encoding normalises against (cd/m²).
const DCI_PEAK_LUMINANCE: f32 = 52.37;
/// DCI reference white luminance (cd/m²).
const DCI_REFERENCE_WHITE: f32 = 48.0;

// Bradford cone-response matrix and its inverse. Only the ICC display path
// adapts an illuminant; the sRGB one renders the DCDM's XYZ as measured.
#[cfg(feature = "icc")]
const BRADFORD: [[f32; 3]; 3] = [
    [0.8951, 0.2664, -0.1614],
    [-0.7502, 1.7135, 0.0367],
    [0.0389, -0.0685, 1.0296],
];
#[cfg(feature = "icc")]
const BRADFORD_INV: [[f32; 3]; 3] = [
    [0.9869929, -0.1470543, 0.1599627],
    [0.4323053, 0.5183603, 0.0492912],
    [-0.0085287, 0.0400428, 0.9684867],
];
// CIE XYZ (D65) → linear sRGB.
const XYZ_D65_TO_SRGB: [[f32; 3]; 3] = [
    [3.240454, -1.537139, -0.498531],
    [-0.969266, 1.876011, 0.041556],
    [0.055643, -0.204026, 1.057225],
];
// D65 as XYZ with Y = 1, x=0.3127 y=0.3290.
#[cfg(any(feature = "icc", test))]
const D65_WHITE_XYZ: [f32; 3] = [0.950_456, 1.0, 1.088_754];

pub(crate) fn mat_vec(m: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

#[cfg(feature = "icc")]
fn mat_mul(a: &[[f32; 3]; 3], b: &[[f32; 3]; 3]) -> [[f32; 3]; 3] {
    let mut r = [[0.0f32; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            for k in 0..3 {
                r[i][j] += a[i][k] * b[k][j];
            }
        }
    }
    r
}

/// Bradford chromatic adaptation from `src` white to `dst` white (both XYZ, Y=1).
#[cfg(feature = "icc")]
fn bradford(src: [f32; 3], dst: [f32; 3]) -> [[f32; 3]; 3] {
    let rs = mat_vec(&BRADFORD, src);
    let rd = mat_vec(&BRADFORD, dst);
    let diag = [
        [rd[0] / rs[0], 0.0, 0.0],
        [0.0, rd[1] / rs[1], 0.0],
        [0.0, 0.0, rd[2] / rs[2]],
    ];
    mat_mul(&BRADFORD_INV, &mat_mul(&diag, &BRADFORD))
}

fn srgb_oetf(u: f32) -> f32 {
    let u = u.clamp(0.0, 1.0);
    if u <= 0.0031308 {
        12.92 * u
    } else {
        1.055 * u.powf(1.0 / 2.4) - 0.055
    }
}

// each 12-bit X'Y'Z' code as peak-relative linear light
fn dcdm_expansion_table() -> Vec<f32> {
    (0..=4095u32)
        .map(|c| (c as f32 / MAX_CODE_12BIT).powf(DCDM_GAMMA))
        .collect()
}

/// Precomputed DCI X'Y'Z' → sRGB display transform.
///
/// Built once, then applied per pixel via LUTs (no per-pixel `powf`).
pub struct XyzToSrgb {
    /// code (0..=4095) → peak-relative linear component (^2.6)
    expand: Vec<f32>,
    /// linear XYZ (rel, Y=1 at ref white) → linear sRGB, folds the Y-scale
    mat: [[f32; 3]; 3],
    /// quantised linear sRGB → 8-bit sRGB (OETF)
    oetf: Vec<u8>,
    // 16 bit linear steps, 4096 would band the shadows at 16 bit
    oetf16: Vec<u16>,
}

impl Default for XyzToSrgb {
    fn default() -> Self {
        Self::new()
    }
}

impl XyzToSrgb {
    pub fn new() -> Self {
        let scale = DCI_PEAK_LUMINANCE / DCI_REFERENCE_WHITE;
        let mut mat = XYZ_D65_TO_SRGB;
        for row in mat.iter_mut() {
            for c in row.iter_mut() {
                *c *= scale;
            }
        }
        let expand = dcdm_expansion_table();
        let oetf = (0..=4095u32)
            .map(|i| (srgb_oetf(i as f32 / 4095.0) * 255.0 + 0.5) as u8)
            .collect();
        let sixteen_bit_full_scale = f32::from(u16::MAX);
        let oetf16 = (0..=u16::MAX)
            .map(|i| {
                (srgb_oetf(f32::from(i) / sixteen_bit_full_scale) * sixteen_bit_full_scale + 0.5)
                    as u16
            })
            .collect();
        Self {
            expand,
            mat,
            oetf,
            oetf16,
        }
    }

    /// One pixel from 12-bit X'Y'Z' code values to 8-bit sRGB.
    pub fn pixel(&self, x: u16, y: u16, z: u16) -> [u8; 3] {
        let xyz = [
            self.expand[x.min(4095) as usize],
            self.expand[y.min(4095) as usize],
            self.expand[z.min(4095) as usize],
        ];
        let rgb = mat_vec(&self.mat, xyz);
        [
            self.oetf[(rgb[0].clamp(0.0, 1.0) * 4095.0) as usize],
            self.oetf[(rgb[1].clamp(0.0, 1.0) * 4095.0) as usize],
            self.oetf[(rgb[2].clamp(0.0, 1.0) * 4095.0) as usize],
        ]
    }

    /// Transform an `xyz12le` rawvideo frame into packed 8-bit sRGB.
    ///
    /// ffmpeg's `xyz12le` puts each 12-bit code in the high bits of a 16-bit
    /// little-endian sample (value = code << 4), so we shift back to the code.
    pub fn frame_xyz12le_to_srgb8(&self, raw: &[u8], out: &mut Vec<u8>) {
        out.clear();
        out.reserve(raw.len() / 2);
        for px in raw.as_chunks::<6>().0 {
            let x = u16::from_le_bytes([px[0], px[1]]) >> 4;
            let y = u16::from_le_bytes([px[2], px[3]]) >> 4;
            let z = u16::from_le_bytes([px[4], px[5]]) >> 4;
            out.extend_from_slice(&self.pixel(x, y, z));
        }
    }

    // full scale, 65535 is white
    pub fn pixel16(&self, x: u16, y: u16, z: u16) -> [u16; 3] {
        let xyz = [x, y, z].map(|code| self.expand[usize::from(code.min(4095))]);
        let rgb = mat_vec(&self.mat, xyz);
        let full_scale = f32::from(u16::MAX);
        rgb.map(|linear| self.oetf16[(linear.clamp(0.0, 1.0) * full_scale + 0.5) as usize])
    }

    pub fn frame_xyz12le_to_srgb16(&self, raw: &[u8], out: &mut Vec<u16>) {
        out.clear();
        out.reserve(raw.len() / 2);
        for px in raw.as_chunks::<6>().0 {
            let x = u16::from_le_bytes([px[0], px[1]]) >> 4;
            let y = u16::from_le_bytes([px[2], px[3]]) >> 4;
            let z = u16::from_le_bytes([px[4], px[5]]) >> 4;
            out.extend_from_slice(&self.pixel16(x, y, z));
        }
    }
}

pub struct XyzToRec709 {
    expand: Vec<f32>,
    matrix: [[f32; 3]; 3],
    // indexed by the square root of linear light, a linear index leaves the gamma encode coarse near black
    encode: Vec<u16>,
}

impl XyzToRec709 {
    pub fn new(space: ColourSpace) -> Result<Self, String> {
        let gamma = space.compressor_xyz_source_gamma().ok_or_else(|| {
            format!("{space:?} has no Rec.709 picture to export to, use rec709 or rec1886")
        })?;
        let scale = f64::from(DCI_PEAK_LUMINANCE / DCI_REFERENCE_WHITE);
        let matrix = inverse_matrix(&as_f64(&REC709_TO_XYZ))
            .map(|row| row.map(|coefficient| (coefficient * scale) as f32));
        let full_scale = f32::from(u16::MAX);
        let encode = (0..=u16::MAX)
            .map(|index| {
                let linear = (f32::from(index) / full_scale).powi(2);
                (linear.powf(1.0 / gamma) * full_scale + 0.5) as u16
            })
            .collect();
        Ok(Self {
            expand: dcdm_expansion_table(),
            matrix,
            encode,
        })
    }

    pub fn pixel(&self, xyz: [u16; 3]) -> [u16; 3] {
        let linear_xyz = xyz.map(|code| self.expand[usize::from(code.min(4095))]);
        let full_scale = f32::from(u16::MAX);
        mat_vec(&self.matrix, linear_xyz)
            .map(|linear| self.encode[(linear.clamp(0.0, 1.0).sqrt() * full_scale + 0.5) as usize])
    }

    pub fn frame_xyz12le_to_rgb48le_inplace(&self, buf: &mut [u8]) {
        // ffmpeg's xyz12le holds each 12-bit code in the high bits of a little-endian 16-bit sample
        map_rgb48_inplace(buf, SampleOrder::Little, |codes| {
            self.pixel(codes.map(|code| code >> 4))
        });
    }
}

#[cfg(feature = "icc")]
pub(crate) mod icc {
    use super::{D65_WHITE_XYZ, DCI_PEAK_LUMINANCE, DCI_REFERENCE_WHITE};
    use super::{RenderingIntent, bradford, dcdm_expansion_table, mat_mul, mat_vec};
    use lcms2::{
        ColorSpaceSignature, Intent, PixelFormat, Profile, ProfileClassSignature, TagSignature,
        Transform,
    };
    use std::path::Path;

    // D50 PCS white (lcms2's XYZ profile connection space).
    const D50_WHITE_XYZ: [f32; 3] = [0.964_212, 1.0, 0.825_188];
    const MAXIMUM_CODE: u16 = 4095;
    const EIGHT_BIT_FULL_SCALE: f32 = 255.0;
    const SIXTEEN_BIT_FULL_SCALE: f32 = 65535.0;
    const XYZ12LE_BYTES_PER_PIXEL: usize = 6;
    const RGB_CHANNELS: usize = 3;
    // output table steps follow the f32 exponent, finer towards black where display curves are steepest
    const OUTPUT_TABLE_MANTISSA_BITS: u32 = 7;
    // 7 bits leave steps of hundreds of 16 bit codes near white
    const DEEP_OUTPUT_TABLE_MANTISSA_BITS: u32 = 12;
    const F32_MANTISSA_BITS: u32 = 23;
    // linear light below this shows as black on any display curve
    const OUTPUT_TABLE_DARKEST: f32 = 1.0 / (1u32 << 24) as f32;
    // a profile carrying any of these converts out of the PCS through a lookup table
    const OUTPUT_LOOKUP_TABLE_TAGS: [TagSignature; 6] = [
        TagSignature::BToA0Tag,
        TagSignature::BToA1Tag,
        TagSignature::BToA2Tag,
        TagSignature::BToD0Tag,
        TagSignature::BToD1Tag,
        TagSignature::BToD2Tag,
    ];

    pub const DEVICE_OUTPUT_CODES: usize = 256;

    // the transform as the accelerator plugin's display tables state it
    pub struct DeviceDisplayTables {
        // each 12-bit code as peak-relative linear light
        pub transfer: Vec<f32>,
        // row major
        pub matrix: [f32; 9],
        // per channel, red first, the light at which each 8-bit code starts
        pub output_thresholds: Vec<f32>,
    }

    // DCI X'Y'Z' to a matrix-shaper monitor profile: one matrix into its linear RGB, then its curves
    pub struct XyzToIcc {
        expand: Vec<f32>,
        // linear XYZ to the profile's linear RGB, with the luminance scale and the D65 to D50 adaptation
        matrix: [[f32; 3]; 3],
        // each channel's 8-bit code, indexed by output_table_index of its linear value
        output_tables: [Vec<u8>; RGB_CHANNELS],
        // each channel's 16-bit code, on the finer DEEP_OUTPUT_TABLE_MANTISSA_BITS spacing
        deep_output_tables: [Vec<u16>; RGB_CHANNELS],
    }

    fn map_intent(i: RenderingIntent) -> Intent {
        match i {
            RenderingIntent::RelativeColorimetric => Intent::RelativeColorimetric,
            RenderingIntent::AbsoluteColorimetric => Intent::AbsoluteColorimetric,
            RenderingIntent::Perceptual => Intent::Perceptual,
            RenderingIntent::Saturation => Intent::Saturation,
        }
    }

    fn output_table_bits(linear: f32, mantissa_bits: u32) -> u32 {
        linear.to_bits() >> (F32_MANTISSA_BITS - mantissa_bits)
    }

    fn output_table_index(linear: f32, mantissa_bits: u32) -> usize {
        if linear.is_nan() || linear <= OUTPUT_TABLE_DARKEST {
            return 0;
        }
        (output_table_bits(linear.min(1.0), mantissa_bits)
            - output_table_bits(OUTPUT_TABLE_DARKEST, mantissa_bits)) as usize
    }

    // the linear light where a table entry's range starts
    fn output_table_start(index: usize, mantissa_bits: u32) -> f32 {
        let first = output_table_bits(OUTPUT_TABLE_DARKEST, mantissa_bits) + index as u32;
        f32::from_bits(first << (F32_MANTISSA_BITS - mantissa_bits))
    }

    // the middle of the linear range each table entry covers
    fn output_table_linear(index: usize, mantissa_bits: u32) -> f32 {
        let low = output_table_start(index, mantissa_bits);
        let high = output_table_start(index + 1, mantissa_bits);
        ((low + high) / 2.0).min(1.0)
    }

    // each channel's encoded value of a grey at every table entry's linear light
    fn encoded_greys(
        out_of_pcs: &Transform<[f32; 3], [f32; 3]>,
        device_to_pcs: &[[f32; 3]; 3],
        mantissa_bits: u32,
    ) -> Vec<[f32; 3]> {
        let entries = output_table_index(1.0, mantissa_bits) + 1;
        let greys: Vec<[f32; 3]> = (0..entries)
            .map(|index| {
                let linear = output_table_linear(index, mantissa_bits);
                mat_vec(device_to_pcs, [linear; 3])
            })
            .collect();
        let mut encoded = vec![[0.0f32; 3]; entries];
        out_of_pcs.transform_pixels(&greys, &mut encoded);
        encoded
    }

    fn inverse(m: &[[f32; 3]; 3]) -> Option<[[f32; 3]; 3]> {
        let cofactor = |row: usize, column: usize| {
            let (r0, r1) = ((row + 1) % 3, (row + 2) % 3);
            let (c0, c1) = ((column + 1) % 3, (column + 2) % 3);
            m[r0][c0] * m[r1][c1] - m[r0][c1] * m[r1][c0]
        };
        let determinant: f32 = (0..3)
            .map(|column| m[0][column] * cofactor(0, column))
            .sum();
        if determinant.abs() < f32::EPSILON {
            return None;
        }
        let mut result = [[0.0f32; 3]; 3];
        for (row, result_row) in result.iter_mut().enumerate() {
            for (column, value) in result_row.iter_mut().enumerate() {
                *value = cofactor(column, row) / determinant;
            }
        }
        Some(result)
    }

    fn open_display_profile(icc_path: &Path) -> Result<Profile, String> {
        let profile = Profile::new_file(icc_path).map_err(|error| {
            format!(
                "{}: cannot read the ICC profile: {error}",
                icc_path.display()
            )
        })?;
        if profile.device_class() != ProfileClassSignature::DisplayClass
            || profile.color_space() != ColorSpaceSignature::RgbData
        {
            return Err(format!(
                "{}: not an RGB display profile",
                icc_path.display()
            ));
        }
        let lookup_table = OUTPUT_LOOKUP_TABLE_TAGS
            .iter()
            .any(|tag| profile.has_tag(*tag));
        if lookup_table || !profile.is_matrix_shaper() {
            return Err(format!(
                "{}: a lookup table profile, only matrix-shaper display profiles are supported",
                icc_path.display()
            ));
        }
        Ok(profile)
    }

    impl XyzToIcc {
        pub fn new(icc_path: &Path, intent: RenderingIntent) -> Result<Self, String> {
            let device = open_display_profile(icc_path)?;
            let pcs = Profile::new_xyz();
            let transform_error = |error: lcms2::Error| {
                format!(
                    "{}: cannot build the ICC transform: {error}",
                    icc_path.display()
                )
            };
            let into_pcs: Transform<[f32; 3], [f32; 3]> = Transform::new(
                &device,
                PixelFormat::RGB_FLT,
                &pcs,
                PixelFormat::XYZ_FLT,
                map_intent(intent),
            )
            .map_err(transform_error)?;
            let out_of_pcs: Transform<[f32; 3], [f32; 3]> = Transform::new(
                &pcs,
                PixelFormat::XYZ_FLT,
                &device,
                PixelFormat::RGB_FLT,
                map_intent(intent),
            )
            .map_err(transform_error)?;

            // the curves map 0 and 1 to themselves, so each primary at full is its PCS column
            let mut primaries = [[0.0f32; 3]; RGB_CHANNELS];
            into_pcs.transform_pixels(
                &[[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                &mut primaries,
            );
            let mut device_to_pcs = [[0.0f32; 3]; 3];
            for (column, primary) in primaries.iter().enumerate() {
                for (row, value) in primary.iter().enumerate() {
                    device_to_pcs[row][column] = *value;
                }
            }
            let pcs_to_device = inverse(&device_to_pcs).ok_or_else(|| {
                format!(
                    "{}: the profile's primaries do not span a colour space",
                    icc_path.display()
                )
            })?;
            let mut matrix = mat_mul(&pcs_to_device, &bradford(D65_WHITE_XYZ, D50_WHITE_XYZ));
            let scale = DCI_PEAK_LUMINANCE / DCI_REFERENCE_WHITE;
            for row in matrix.iter_mut() {
                for c in row.iter_mut() {
                    *c *= scale;
                }
            }

            // a grey of linear value v reads every channel's curve at v
            let encoded = encoded_greys(&out_of_pcs, &device_to_pcs, OUTPUT_TABLE_MANTISSA_BITS);
            let output_tables = std::array::from_fn(|channel| {
                encoded
                    .iter()
                    .map(|rgb| (rgb[channel].clamp(0.0, 1.0) * EIGHT_BIT_FULL_SCALE + 0.5) as u8)
                    .collect()
            });
            let deep_encoded =
                encoded_greys(&out_of_pcs, &device_to_pcs, DEEP_OUTPUT_TABLE_MANTISSA_BITS);
            let deep_output_tables = std::array::from_fn(|channel| {
                deep_encoded
                    .iter()
                    .map(|rgb| (rgb[channel].clamp(0.0, 1.0) * SIXTEEN_BIT_FULL_SCALE + 0.5) as u16)
                    .collect()
            });
            Ok(Self {
                expand: dcdm_expansion_table(),
                matrix,
                output_tables,
                deep_output_tables,
            })
        }

        // the device shows the largest code whose threshold the light reaches, as these tables do
        pub fn device_tables(&self) -> DeviceDisplayTables {
            let output_thresholds = self
                .output_tables
                .iter()
                .flat_map(|table| {
                    (0..DEVICE_OUTPUT_CODES).map(move |code| {
                        match table.iter().position(|&shown| usize::from(shown) >= code) {
                            // every light shows at least the darkest entry's code
                            Some(0) => f32::MIN,
                            Some(index) => output_table_start(index, OUTPUT_TABLE_MANTISSA_BITS),
                            None => f32::MAX,
                        }
                    })
                })
                .collect();
            DeviceDisplayTables {
                transfer: self.expand.clone(),
                matrix: std::array::from_fn(|at| self.matrix[at / 3][at % 3]),
                output_thresholds,
            }
        }

        pub fn pixel(&self, x: u16, y: u16, z: u16) -> [u8; 3] {
            let xyz = [x, y, z].map(|code| self.expand[usize::from(code.min(MAXIMUM_CODE))]);
            let rgb = mat_vec(&self.matrix, xyz);
            std::array::from_fn(|channel| {
                self.output_tables[channel]
                    [output_table_index(rgb[channel], OUTPUT_TABLE_MANTISSA_BITS)]
            })
        }

        // full scale, 65535 is the profile's white
        pub fn pixel16(&self, x: u16, y: u16, z: u16) -> [u16; 3] {
            let xyz = [x, y, z].map(|code| self.expand[usize::from(code.min(MAXIMUM_CODE))]);
            let rgb = mat_vec(&self.matrix, xyz);
            std::array::from_fn(|channel| {
                self.deep_output_tables[channel]
                    [output_table_index(rgb[channel], DEEP_OUTPUT_TABLE_MANTISSA_BITS)]
            })
        }

        /// Transform an `xyz12le` rawvideo frame into packed 8-bit device RGB.
        pub fn frame_xyz12le_to_rgb8(&self, raw: &[u8], out: &mut Vec<u8>) {
            out.clear();
            out.reserve(raw.len() / XYZ12LE_BYTES_PER_PIXEL * RGB_CHANNELS);
            for px in raw.as_chunks::<XYZ12LE_BYTES_PER_PIXEL>().0 {
                let x = u16::from_le_bytes([px[0], px[1]]) >> 4;
                let y = u16::from_le_bytes([px[2], px[3]]) >> 4;
                let z = u16::from_le_bytes([px[4], px[5]]) >> 4;
                out.extend_from_slice(&self.pixel(x, y, z));
            }
        }

        pub fn frame_xyz12le_to_rgb16(&self, raw: &[u8], out: &mut Vec<u16>) {
            out.clear();
            out.reserve(raw.len() / XYZ12LE_BYTES_PER_PIXEL * RGB_CHANNELS);
            for px in raw.as_chunks::<XYZ12LE_BYTES_PER_PIXEL>().0 {
                let x = u16::from_le_bytes([px[0], px[1]]) >> 4;
                let y = u16::from_le_bytes([px[2], px[3]]) >> 4;
                let z = u16::from_le_bytes([px[4], px[5]]) >> 4;
                out.extend_from_slice(&self.pixel16(x, y, z));
            }
        }
    }

    #[cfg(test)]
    pub(crate) mod tests {
        use super::*;
        use crate::colour::{DCDM_GAMMA, MAX_CODE_12BIT};
        use lcms2::{CIExyY, CIExyYTRIPLE, Flags, ToneCurve};
        use std::path::PathBuf;

        // codes 0 to 4095 in steps that land between the table entries
        const TEST_GRID_STEP: usize = 45;
        const SRGB_PARAMETRIC_TYPE: i16 = 4;
        const SRGB_CURVE: [f64; 5] = [2.4, 1.0 / 1.055, 0.055 / 1.055, 1.0 / 12.92, 0.04045];
        const PURE_GAMMA: f64 = 2.2;

        fn chromaticity(x: f64, y: f64) -> CIExyY {
            CIExyY { x, y, Y: 1.0 }
        }

        fn d65_rgb_profile(primaries: [(f64, f64); 3], curve: &ToneCurve) -> Profile {
            let [red, green, blue] = primaries.map(|(x, y)| chromaticity(x, y));
            Profile::new_rgb(
                &chromaticity(0.3127, 0.3290),
                &CIExyYTRIPLE {
                    Red: red,
                    Green: green,
                    Blue: blue,
                },
                &[curve, curve, curve],
            )
            .unwrap()
        }

        pub(crate) fn display_p3_profile() -> Profile {
            d65_rgb_profile(
                [(0.680, 0.320), (0.265, 0.690), (0.150, 0.060)],
                &ToneCurve::new_parametric(SRGB_PARAMETRIC_TYPE, &SRGB_CURVE).unwrap(),
            )
        }

        // sRGB primaries with a plain power curve, which has no linear toe near black
        fn pure_gamma_profile() -> Profile {
            d65_rgb_profile(
                [(0.640, 0.330), (0.300, 0.600), (0.150, 0.060)],
                &ToneCurve::new(PURE_GAMMA),
            )
        }

        pub(crate) fn written(profile: &Profile, directory: &Path, name: &str) -> PathBuf {
            let path = directory.join(name);
            std::fs::write(&path, profile.icc().unwrap()).unwrap();
            path
        }

        fn grid() -> Vec<[u16; 3]> {
            let steps: Vec<u16> = (0..=MAXIMUM_CODE).step_by(TEST_GRID_STEP).collect();
            let mut codes = Vec::new();
            for &x in &steps {
                for &y in &steps {
                    for &z in &steps {
                        codes.push([x, y, z]);
                    }
                }
            }
            codes
        }

        // littleCMS run on every pixel, in 8-bit code values before rounding
        fn direct_littlecms(path: &Path, codes: &[[u16; 3]]) -> Vec<[f32; 3]> {
            let device = Profile::new_file(path).unwrap();
            let transform: Transform<[f32; 3], [f32; 3]> = Transform::new(
                &Profile::new_xyz(),
                PixelFormat::XYZ_FLT,
                &device,
                PixelFormat::RGB_FLT,
                Intent::RelativeColorimetric,
            )
            .unwrap();
            let mut to_pcs = bradford(D65_WHITE_XYZ, D50_WHITE_XYZ);
            for row in to_pcs.iter_mut() {
                for c in row.iter_mut() {
                    *c *= DCI_PEAK_LUMINANCE / DCI_REFERENCE_WHITE;
                }
            }
            let pcs: Vec<[f32; 3]> = codes
                .iter()
                .map(|code| {
                    let linear =
                        code.map(|code| (f32::from(code) / MAX_CODE_12BIT).powf(DCDM_GAMMA));
                    mat_vec(&to_pcs, linear)
                })
                .collect();
            let mut rgb = vec![[0.0f32; 3]; codes.len()];
            transform.transform_pixels(&pcs, &mut rgb);
            rgb.iter()
                .map(|pixel| pixel.map(|value| value.clamp(0.0, 1.0) * EIGHT_BIT_FULL_SCALE))
                .collect()
        }

        fn largest_error_against_littlecms(profile: &Profile) -> f32 {
            let directory = tempfile::tempdir().unwrap();
            let path = written(profile, directory.path(), "display.icc");
            let transform = XyzToIcc::new(&path, RenderingIntent::RelativeColorimetric).unwrap();
            let codes = grid();
            codes
                .iter()
                .zip(direct_littlecms(&path, &codes))
                .flat_map(|([x, y, z], expected)| {
                    let shown = transform.pixel(*x, *y, *z);
                    (0..RGB_CHANNELS)
                        .map(move |channel| (f32::from(shown[channel]) - expected[channel]).abs())
                })
                .fold(0.0, f32::max)
        }

        #[test]
        fn every_code_lands_within_one_code_value_of_littlecms() {
            for (name, profile) in [
                ("sRGB", Profile::new_srgb()),
                ("Display P3", display_p3_profile()),
                ("gamma 2.2", pure_gamma_profile()),
            ] {
                let error = largest_error_against_littlecms(&profile);
                eprintln!("{name}: largest error {error} code values");
                assert!(error < 1.0, "{name} is {error} code values off littleCMS");
            }
        }

        #[test]
        fn the_sixteen_bit_transform_agrees_with_the_eight_bit_one() {
            let directory = tempfile::tempdir().unwrap();
            for profile in [Profile::new_srgb(), display_p3_profile()] {
                let path = written(&profile, directory.path(), "display.icc");
                let transform =
                    XyzToIcc::new(&path, RenderingIntent::RelativeColorimetric).unwrap();
                assert_eq!(transform.pixel16(0, 0, 0), [0, 0, 0]);
                // the brightest code clips red on both profiles
                assert_eq!(transform.pixel(4095, 4095, 4095)[0], u8::MAX);
                assert_eq!(transform.pixel16(4095, 4095, 4095)[0], u16::MAX);
                crate::colour::tests_display::assert_sixteen_bit_follows_eight_bit(
                    |[x, y, z]| transform.pixel(x, y, z),
                    |[x, y, z]| transform.pixel16(x, y, z),
                );
            }
        }

        // the largest code whose threshold the light reaches, 0 when none does, as grok.h states
        fn device_code(thresholds: &[f32], light: f32) -> usize {
            thresholds
                .iter()
                .rposition(|threshold| *threshold <= light)
                .unwrap_or(0)
        }

        #[test]
        fn the_device_thresholds_pick_the_code_the_cpu_tables_pick() {
            let directory = tempfile::tempdir().unwrap();
            for (name, profile) in [
                ("sRGB", Profile::new_srgb()),
                ("Display P3", display_p3_profile()),
                ("gamma 2.2", pure_gamma_profile()),
            ] {
                let path = written(&profile, directory.path(), "display.icc");
                let transform =
                    XyzToIcc::new(&path, RenderingIntent::RelativeColorimetric).unwrap();
                let tables = transform.device_tables();
                assert_eq!(
                    tables.output_thresholds.len(),
                    RGB_CHANNELS * DEVICE_OUTPUT_CODES
                );
                let entries = transform.output_tables[0].len();
                // every entry's start, the light just below it, and lights outside 0 to 1
                let mut lights = vec![-1.0, 0.0, OUTPUT_TABLE_DARKEST, 1.0, 1.5, f32::MAX];
                for index in 0..entries {
                    let start = output_table_start(index, OUTPUT_TABLE_MANTISSA_BITS);
                    lights.extend([
                        start,
                        f32::from_bits(start.to_bits() - 1),
                        output_table_linear(index, OUTPUT_TABLE_MANTISSA_BITS),
                    ]);
                }
                for (channel, table) in transform.output_tables.iter().enumerate() {
                    let thresholds = &tables.output_thresholds
                        [channel * DEVICE_OUTPUT_CODES..(channel + 1) * DEVICE_OUTPUT_CODES];
                    assert!(
                        thresholds.windows(2).all(|pair| pair[0] <= pair[1]),
                        "{name}"
                    );
                    for &light in &lights {
                        assert_eq!(
                            device_code(thresholds, light),
                            usize::from(
                                table[output_table_index(light, OUTPUT_TABLE_MANTISSA_BITS)]
                            ),
                            "{name} channel {channel} at light {light:e}"
                        );
                    }
                }
            }
        }

        fn refusal(path: &Path) -> String {
            match XyzToIcc::new(path, RenderingIntent::RelativeColorimetric) {
                Ok(_) => panic!("{} was accepted", path.display()),
                Err(error) => error,
            }
        }

        #[test]
        fn a_profile_this_transform_cannot_run_is_refused_by_name() {
            let directory = tempfile::tempdir().unwrap();
            let missing = directory.path().join("missing.icc");
            let garbage = directory.path().join("garbage.icc");
            std::fs::write(&garbage, b"not an icc profile").unwrap();
            let lab = written(
                &Profile::new_lab4_context(
                    lcms2::GlobalContext::new(),
                    &chromaticity(0.3457, 0.3585),
                )
                .unwrap(),
                directory.path(),
                "lab.icc",
            );
            let grey = written(
                &Profile::new_gray(&chromaticity(0.3127, 0.3290), &ToneCurve::new(PURE_GAMMA))
                    .unwrap(),
                directory.path(),
                "grey.icc",
            );
            // an sRGB profile that also converts out of the PCS through a table
            let srgb = Profile::new_srgb();
            let link_transform: Transform<[u8; 3], [u8; 3]> = Transform::new(
                &srgb,
                PixelFormat::RGB_8,
                &srgb,
                PixelFormat::RGB_8,
                Intent::RelativeColorimetric,
            )
            .unwrap();
            let link = Profile::new_device_link(&link_transform, 4.3, Flags::default()).unwrap();
            let lcms2::Tag::Pipeline(table) = link.read_tag(TagSignature::AToB0Tag) else {
                panic!("a device link holds its pipeline in AToB0");
            };
            let mut lookup_table = Profile::new_srgb();
            assert!(lookup_table.write_tag(TagSignature::BToA0Tag, lcms2::Tag::Pipeline(table)));
            let lookup_table = written(&lookup_table, directory.path(), "lookup_table.icc");

            for (path, reason) in [
                (&missing, "cannot read"),
                (&garbage, "cannot read"),
                (&lab, "not an RGB display profile"),
                (&grey, "not an RGB display profile"),
                (&lookup_table, "lookup table"),
            ] {
                let error = refusal(path);
                assert!(error.contains(&path.display().to_string()), "{error}");
                assert!(error.contains(reason), "{error}");
            }
        }
    }
}

#[cfg(feature = "icc")]
pub use icc::{DeviceDisplayTables, XyzToIcc};

#[cfg(test)]
mod tests_display {
    use super::*;

    // DCI white x=0.314 y=0.351 as XYZ with Y = 1, for the codes a picture graded
    // against the projector's own white carries.
    const DCI_WHITE_XYZ: [f32; 3] = [0.894_587, 1.0, 0.954_416];

    /// A white's 12-bit X'Y'Z' codes at `luminance` of the DCI reference white.
    fn white_codes(white: [f32; 3], luminance: f32) -> [u16; 3] {
        let mut codes = [0u16; 3];
        for i in 0..3 {
            let peak = white[i] * luminance * DCI_REFERENCE_WHITE / DCI_PEAK_LUMINANCE;
            codes[i] = (peak.powf(1.0 / DCDM_GAMMA) * MAX_CODE_12BIT).round() as u16;
        }
        codes
    }

    /// Encoding Rec.709 to X'Y'Z' and previewing it has to return the picture
    /// that went in. An illuminant adaptation on one side only is what broke
    /// this, and it showed up as a desaturated, faintly magenta preview of every
    /// DCP built from a Rec.709 master.
    #[test]
    fn the_preview_inverts_the_rec709_encode() {
        let encode = DcdmTransform::to_xyz(ColourSpace::Rec709).unwrap();
        let preview = XyzToSrgb::new();
        // gamma 2.2 on the way in against the sRGB OETF on the way out costs a
        // code or two, so this is not bit-exact
        const TOLERANCE: i32 = 3;
        for rgb16 in [
            [65535u16, 65535, 65535],
            [65535, 0, 0],
            [0, 65535, 0],
            [0, 0, 65535],
            [32768, 32768, 32768],
            [49152, 16384, 32768],
        ] {
            let xyz = encode.pixel(rgb16, 4095);
            let out = preview.pixel(xyz[0], xyz[1], xyz[2]);
            for channel in 0..3 {
                let want = (f32::from(rgb16[channel]) / 65535.0 * 255.0).round() as i32;
                let got = i32::from(out[channel]);
                assert!(
                    (got - want).abs() <= TOLERANCE,
                    "channel {channel} of {rgb16:?} came back {got}, not {want} (got {out:?})"
                );
            }
        }
    }

    #[test]
    fn the_rec709_export_inverts_the_encode_at_both_gammas() {
        for (space, gamma) in [
            (ColourSpace::Rec709, REC709_GAMMA),
            (ColourSpace::Rec1886, BT1886_GAMMA),
        ] {
            assert_round_trip(space, gamma);
        }
    }

    fn assert_round_trip(space: ColourSpace, gamma: f32) {
        // compared in linear light: the gamma encode stretches the 12-bit X'Y'Z' step near black
        const TOLERANCE_LINEAR: f32 = 0.002;
        let encode = DcdmTransform::to_xyz(space).unwrap();
        let export = XyzToRec709::new(space).unwrap();
        let linear = |code: u16| (f32::from(code) / 65535.0).powf(gamma);
        for rgb16 in [
            [65535u16, 65535, 65535],
            [65535, 0, 0],
            [0, 65535, 0],
            [0, 0, 65535],
            [32768, 32768, 32768],
            [49152, 16384, 32768],
            [4096, 4096, 4096],
            [0, 0, 0],
        ] {
            let out = export.pixel(encode.pixel(rgb16, 4095));
            for channel in 0..3 {
                let error = (linear(out[channel]) - linear(rgb16[channel])).abs();
                assert!(
                    error <= TOLERANCE_LINEAR,
                    "{space:?}: channel {channel} of {rgb16:?} came back {out:?}, {error} off in linear light"
                );
            }
        }
    }

    #[test]
    fn the_rec709_export_puts_dci_white_at_full_scale() {
        let export = XyzToRec709::new(ColourSpace::Rec709).unwrap();
        let mut frame: Vec<u8> = white_codes(D65_WHITE_XYZ, 1.0)
            .iter()
            .flat_map(|code| (code << 4).to_le_bytes())
            .collect();
        export.frame_xyz12le_to_rgb48le_inplace(&mut frame);
        for channel in frame.as_chunks::<2>().0 {
            let code = u16::from_le_bytes(*channel);
            assert!(code >= 65000, "white exported as {frame:?}");
        }
    }

    #[test]
    fn the_rec709_export_refuses_a_space_with_other_primaries() {
        assert!(XyzToRec709::new(ColourSpace::P3).is_err());
    }

    #[test]
    fn black_maps_to_black() {
        let t = XyzToSrgb::new();
        assert_eq!(t.pixel(0, 0, 0), [0, 0, 0]);
    }

    #[test]
    fn d65_reference_white_maps_to_srgb_white() {
        let t = XyzToSrgb::new();
        let [x, y, z] = white_codes(D65_WHITE_XYZ, 1.0);
        let rgb = t.pixel(x, y, z);
        // neutral and near full-scale
        for c in rgb {
            assert!(c >= 253, "channel {c} not near 255 for D65 white {rgb:?}");
        }
    }

    #[test]
    fn dci_white_chromaticity_renders_green() {
        // The transform adapts no illuminant, so a picture graded against DCI
        // white shows the green cast it measures rather than being neutralised.
        // Neutralising it is what tinted every DCP built from a D65 master.
        let t = XyzToSrgb::new();
        let [x, y, z] = white_codes(DCI_WHITE_XYZ, 1.0);
        let [r, g, b] = t.pixel(x, y, z);
        assert!(
            g > r && g > b,
            "DCI white should stay green, got {:?}",
            [r, g, b]
        );
    }

    #[test]
    fn mid_grey_is_neutral_and_between_black_and_white() {
        let t = XyzToSrgb::new();
        let codes = white_codes(D65_WHITE_XYZ, 0.18);
        let rgb = t.pixel(codes[0], codes[1], codes[2]);
        let max = *rgb.iter().max().unwrap();
        let min = *rgb.iter().min().unwrap();
        assert!(max - min <= 2, "mid grey not neutral: {rgb:?}");
        assert!(
            min > 0 && max < 255,
            "mid grey not between black and white: {rgb:?}"
        );
    }

    #[test]
    fn transform_is_monotonic_on_the_neutral_axis() {
        let t = XyzToSrgb::new();
        let mut prev = 0u8;
        for step in 0..=8u16 {
            let code = step * 500;
            let g = t.pixel(code, code, code)[1];
            assert!(
                g >= prev,
                "green not monotonic at code {code}: {g} < {prev}"
            );
            prev = g;
        }
    }

    #[test]
    fn frame_transform_matches_per_pixel() {
        let t = XyzToSrgb::new();
        // two pixels as xyz12le (code << 4)
        let codes: [(u16, u16, u16); 2] = [(2000, 2048, 2100), (0, 0, 0)];
        let mut raw = Vec::new();
        for (x, y, z) in codes {
            raw.extend_from_slice(&(x << 4).to_le_bytes());
            raw.extend_from_slice(&(y << 4).to_le_bytes());
            raw.extend_from_slice(&(z << 4).to_le_bytes());
        }
        let mut out = Vec::new();
        t.frame_xyz12le_to_srgb8(&raw, &mut out);
        assert_eq!(&out[0..3], &t.pixel(2000, 2048, 2100));
        assert_eq!(&out[3..6], &[0, 0, 0]);
        let mut deep = Vec::new();
        t.frame_xyz12le_to_srgb16(&raw, &mut deep);
        assert_eq!(&deep[0..3], &t.pixel16(2000, 2048, 2100));
        assert_eq!(&deep[3..6], &[0, 0, 0]);
    }

    // grey codes, then colours whose channels move apart
    pub(crate) fn code_sweep() -> impl Iterator<Item = [u16; 3]> {
        let greys = (0..=4095u16).map(|code| [code; 3]);
        let colours = (0..=4095u16).map(|code| [code, 4095 - code, code / 2]);
        greys.chain(colours)
    }

    // the high byte of the 16 bit result against the 8 bit one, at most 1 apart
    pub(crate) fn assert_sixteen_bit_follows_eight_bit(
        eight_bit: impl Fn([u16; 3]) -> [u8; 3],
        sixteen_bit: impl Fn([u16; 3]) -> [u16; 3],
    ) {
        for codes in code_sweep() {
            let narrow = eight_bit(codes);
            let deep = sixteen_bit(codes);
            for channel in 0..3 {
                let high_byte = deep[channel] >> 8;
                assert!(
                    high_byte.abs_diff(u16::from(narrow[channel])) <= 1,
                    "codes {codes:?} gave {deep:?} at 16 bits and {narrow:?} at 8 bits"
                );
            }
        }
    }

    #[test]
    fn the_sixteen_bit_transform_spans_black_to_full_scale() {
        let t = XyzToSrgb::new();
        assert_eq!(t.pixel16(0, 0, 0), [0, 0, 0]);
        // no code clips all three channels, the brightest one clips red
        assert_eq!(t.pixel(4095, 4095, 4095)[0], u8::MAX);
        assert_eq!(t.pixel16(4095, 4095, 4095)[0], u16::MAX);
    }

    #[test]
    fn the_sixteen_bit_transform_agrees_with_the_eight_bit_one() {
        let t = XyzToSrgb::new();
        assert_sixteen_bit_follows_eight_bit(
            |[x, y, z]| t.pixel(x, y, z),
            |[x, y, z]| t.pixel16(x, y, z),
        );
    }

    #[test]
    fn the_sixteen_bit_transform_keeps_steps_the_eight_bit_one_rounds_away() {
        let t = XyzToSrgb::new();
        let distinct = |values: Vec<u16>| {
            let mut values = values;
            values.dedup();
            values.len()
        };
        let grey_ramp = 1000..1100u16;
        let narrow = distinct(
            grey_ramp
                .clone()
                .map(|code| u16::from(t.pixel(code, code, code)[1]))
                .collect(),
        );
        let deep = distinct(
            grey_ramp
                .map(|code| t.pixel16(code, code, code)[1])
                .collect(),
        );
        assert!(
            deep > narrow * 4,
            "100 grey codes gave {deep} levels at 16 bits and {narrow} at 8 bits"
        );
    }

    // Generate an sRGB ICC in-test and push D65 white through the ICC engine.
    // sRGB is our built-in target, so the result must land near-neutral white.
    #[cfg(feature = "icc")]
    #[test]
    fn icc_path_maps_d65_white_to_plausible_neutral() {
        let icc = lcms2::Profile::new_srgb().icc().unwrap();
        let path = std::env::temp_dir().join(format!("postkit-srgb-{}.icc", uuid::Uuid::new_v4()));
        std::fs::write(&path, &icc).unwrap();

        let t = XyzToIcc::new(&path, RenderingIntent::RelativeColorimetric).unwrap();
        let [x, y, z] = white_codes(D65_WHITE_XYZ, 1.0);
        let mut raw = Vec::new();
        raw.extend_from_slice(&(x << 4).to_le_bytes());
        raw.extend_from_slice(&(y << 4).to_le_bytes());
        raw.extend_from_slice(&(z << 4).to_le_bytes());
        let mut out = Vec::new();
        t.frame_xyz12le_to_rgb8(&raw, &mut out);

        let max = *out.iter().max().unwrap();
        let min = *out.iter().min().unwrap();
        assert!(
            max >= 240,
            "D65 white not near full-scale through ICC: {out:?}"
        );
        assert!(max - min <= 8, "D65 white not neutral through ICC: {out:?}");
        std::fs::remove_file(&path).ok();
    }
}

#[cfg(test)]
mod tests_xyz {
    use super::*;

    // Independent reference: display-referred Rec.709 RGB (16-bit) → 16-bit
    // X'Y'Z', done in f64 with no LUTs. gamma 2.2 → Rec.709/D65 matrix ×
    // (48/52.37) → 2.6 out, matching libdcp rec709_to_xyz + rgb_xyz.cc and
    // grok's applyXYZTransform. Derived from the spec, not from the impl.
    fn expected_xyz16(rgb: [u16; 3]) -> [u16; 3] {
        let coeff = 48.0f64 / 52.37;
        let m = [
            [0.4124564, 0.3575761, 0.1804375],
            [0.2126729, 0.7151522, 0.0721750],
            [0.0193339, 0.1191920, 0.9503041],
        ];
        let lin: Vec<f64> = rgb
            .iter()
            .map(|&v| (v as f64 / 65535.0).powf(2.2))
            .collect();
        let mut out = [0u16; 3];
        for (i, row) in m.iter().enumerate() {
            let xyz = (row[0] * lin[0] + row[1] * lin[1] + row[2] * lin[2]) * coeff;
            out[i] = (xyz.clamp(0.0, 1.0).powf(1.0 / 2.6) * 65535.0 + 0.5) as u16;
        }
        out
    }

    fn run(rgb: [u16; 3]) -> [u16; 3] {
        let mut buf = Vec::new();
        for c in rgb {
            buf.extend_from_slice(&c.to_be_bytes());
        }
        rgb_to_xyz_inplace(&mut buf);
        [
            u16::from_be_bytes([buf[0], buf[1]]),
            u16::from_be_bytes([buf[2], buf[3]]),
            u16::from_be_bytes([buf[4], buf[5]]),
        ]
    }

    // f32 arithmetic and the linearization table cost a few codes against the
    // f64 reference
    fn assert_close(got: [u16; 3], want: [u16; 3]) {
        for i in 0..3 {
            let d = (got[i] as i32 - want[i] as i32).abs();
            assert!(d <= 4, "channel {i}: got {got:?} want {want:?} (Δ{d})");
        }
    }

    #[test]
    fn black_stays_black() {
        assert_eq!(run([0, 0, 0]), [0, 0, 0]);
    }

    #[test]
    fn red_matches_reference() {
        // solid Rec.709 red; scaled to 12-bit this is grok's [2817, 2183, 870]
        let got = run([65535, 0, 0]);
        assert_close(got, expected_xyz16([65535, 0, 0]));
        let grok12 = [2817u16, 2183, 870];
        for (i, &g) in grok12.iter().enumerate() {
            let twelve = (got[i] as u32 * 4095 / 65535) as i32;
            assert!(
                (twelve - g as i32).abs() <= 2,
                "12-bit {i}: {twelve} vs grok {g}"
            );
        }
    }

    #[test]
    fn white_matches_reference() {
        // DCI companding puts white Y below full code, not at 65535
        let got = run([65535, 65535, 65535]);
        assert_close(got, expected_xyz16([65535, 65535, 65535]));
        assert!(got[1] < 64000, "white Y must be companded, got {}", got[1]);
    }

    #[test]
    fn mid_grey_matches_reference() {
        let rgb = [32768, 32768, 32768];
        assert_close(run(rgb), expected_xyz16(rgb));
    }

    // Independent 12-bit reference for a source that is not Rec.709: linearise
    // with the space's own gamma, apply its published RGB->XYZ matrix, compand
    // to the DCI reference white, encode with 2.6.
    fn expected_xyz12(rgb: [u16; 3], matrix: [[f64; 3]; 3], gamma: f64) -> [u16; 3] {
        let coeff = 48.0f64 / 52.37;
        let lin: Vec<f64> = rgb
            .iter()
            .map(|&v| (v as f64 / 65535.0).powf(gamma))
            .collect();
        let mut out = [0u16; 3];
        for (i, row) in matrix.iter().enumerate() {
            let xyz = (row[0] * lin[0] + row[1] * lin[1] + row[2] * lin[2]) * coeff;
            out[i] = (xyz.clamp(0.0, 1.0).powf(1.0 / 2.6) * 4095.0 + 0.5) as u16;
        }
        out
    }

    // SMPTE RP 431-2 P3-DCI primaries with the DCI white point, gamma 2.6.
    const P3_DCI_TO_XYZ: [[f64; 3]; 3] = [
        [0.4451698, 0.2771344, 0.1722827],
        [0.2094917, 0.7215952, 0.0689131],
        [0.0, 0.0470606, 0.9073747],
    ];
    // ITU-R BT.2020 primaries with D65, gamma 2.4.
    const REC2020_TO_XYZ: [[f64; 3]; 3] = [
        [0.6369580, 0.1446169, 0.1688810],
        [0.2627002, 0.6779981, 0.0593017],
        [0.0, 0.0280727, 1.0609851],
    ];

    #[test]
    fn p3_source_matches_a_published_matrix() {
        let transform = DcdmTransform::to_xyz(ColourSpace::P3).unwrap();
        for rgb in [[65535u16, 0, 0], [0, 65535, 0], [65535; 3], [32768; 3]] {
            let got = transform.pixel(rgb, 4095);
            let want = expected_xyz12(rgb, P3_DCI_TO_XYZ, 2.6);
            for i in 0..3 {
                let d = (got[i] as i32 - want[i] as i32).abs();
                assert!(d <= 2, "{rgb:?} channel {i}: got {got:?} want {want:?}");
            }
        }
    }

    #[test]
    fn rec2020_source_matches_a_published_matrix() {
        let transform = DcdmTransform::to_xyz(ColourSpace::Rec2020).unwrap();
        for rgb in [[65535u16, 0, 0], [0, 0, 65535], [65535; 3], [32768; 3]] {
            let got = transform.pixel(rgb, 4095);
            let want = expected_xyz12(rgb, REC2020_TO_XYZ, 2.4);
            for i in 0..3 {
                let d = (got[i] as i32 - want[i] as i32).abs();
                assert!(d <= 2, "{rgb:?} channel {i}: got {got:?} want {want:?}");
            }
        }
    }

    #[test]
    fn a_wide_gamut_source_is_not_silently_read_as_rec709() {
        let red = [65535u16, 0, 0];
        let rec709 = DcdmTransform::to_xyz(ColourSpace::Rec709)
            .unwrap()
            .pixel(red, 4095);
        for space in [ColourSpace::P3, ColourSpace::Rec2020] {
            let got = DcdmTransform::to_xyz(space).unwrap().pixel(red, 4095);
            assert!(
                got[0] > rec709[0],
                "{space:?} red must reach further than Rec.709 red: {got:?} vs {rec709:?}"
            );
        }
        for (i, grok) in [2817i32, 2183, 870].iter().enumerate() {
            let d = (rec709[i] as i32 - grok).abs();
            assert!(d <= 2, "Rec.709 red {rec709:?} vs grok's published values");
        }
    }

    #[test]
    fn the_scene_referred_spaces_are_refused() {
        for space in [ColourSpace::Aces, ColourSpace::AcesCg] {
            let err = DcdmTransform::to_xyz(space).unwrap_err();
            assert!(err.contains("3D LUT"), "{space:?}: {err}");
        }
    }

    // ITU-R BT.709 primaries with D65, the sRGB matrix, gamma 2.2.
    const REC709_TO_XYZ: [[f64; 3]; 3] = [
        [0.4124564, 0.3575761, 0.1804375],
        [0.2126729, 0.7151522, 0.0721750],
        [0.0193339, 0.1191920, 0.9503041],
    ];
    // the LogC3 code value ARRI publishes for an 18% grey card at EI 800
    const LOGC3_GREY_CODE: f64 = 0.391;
    // a LogC3 code decoding above 1.0 scene linear
    const LOGC3_OVER_WHITE_CODE: f64 = 0.6;
    // the f constant, the LogC3 code decoding to 0 scene linear
    const LOGC3_BLACK_CODE: f64 = 0.092809;

    #[test]
    fn logc_grey_matches_rec709_grey() {
        let code = (LOGC3_GREY_CODE * 65535.0).round() as u16;
        let got = DcdmTransform::to_xyz(ColourSpace::LogC)
            .unwrap()
            .pixel([code; 3], 4095);

        // 0.18 linear on all three channels through the Rec.709 arm: both are
        // D65 neutral at the same luminance, so they land on the same X'Y'Z'
        let coeff = 48.0f64 / 52.37;
        let mut want = [0u16; 3];
        for (i, row) in REC709_TO_XYZ.iter().enumerate() {
            let xyz = (row[0] + row[1] + row[2]) * 0.18 * coeff;
            want[i] = (xyz.powf(1.0 / 2.6) * 4095.0).round() as u16;
        }

        for i in 0..3 {
            let d = (got[i] as i32 - want[i] as i32).abs();
            assert!(d <= 1, "channel {i}: got {got:?} want {want:?}");
        }
    }

    #[test]
    fn logc_above_diffuse_white_clips() {
        let transform = DcdmTransform::to_xyz(ColourSpace::LogC).unwrap();
        let clipped = transform.pixel([65535; 3], 4095);
        assert_eq!(clipped, [4095; 3]);
        let code = (LOGC3_OVER_WHITE_CODE * 65535.0).round() as u16;
        assert_eq!(transform.pixel([code; 3], 4095), clipped);
    }

    #[test]
    fn logc_black_is_black() {
        let code = (LOGC3_BLACK_CODE * 65535.0) as u16;
        let got = DcdmTransform::to_xyz(ColourSpace::LogC)
            .unwrap()
            .pixel([code; 3], 4095);
        assert_eq!(got, [0, 0, 0]);
    }

    #[test]
    fn the_frame_forms_agree_with_the_pixel_form() {
        let transform = DcdmTransform::to_xyz(ColourSpace::P3).unwrap();
        let pixels = [[65535u16, 0, 0], [0, 32768, 12345]];

        let mut le = Vec::new();
        let mut be = Vec::new();
        for px in pixels {
            for c in px {
                le.extend_from_slice(&c.to_le_bytes());
                be.extend_from_slice(&c.to_be_bytes());
            }
        }
        let mut out = vec![0u16; 6];
        transform.frame_rgb48le(&le, 65535, &mut out);
        let mut le_in_place = le.clone();
        transform.frame_rgb48_inplace(&mut le_in_place, SampleOrder::Little);
        transform.frame_rgb48_inplace(&mut be, SampleOrder::Big);

        for (i, px) in pixels.iter().enumerate() {
            let want = transform.pixel(*px, 65535);
            assert_eq!(&out[i * 3..i * 3 + 3], &want, "rgb48le pixel {i}");
            for (c, want_channel) in want.iter().enumerate() {
                let off = i * 6 + c * 2;
                assert_eq!(
                    u16::from_be_bytes([be[off], be[off + 1]]),
                    *want_channel,
                    "rgb48be pixel {i} channel {c}"
                );
                assert_eq!(
                    u16::from_le_bytes([le_in_place[off], le_in_place[off + 1]]),
                    *want_channel,
                    "in place rgb48le pixel {i} channel {c}"
                );
            }
        }
    }
}

#[cfg(test)]
mod tests_rec709 {
    use super::*;

    const TWELVE_BIT_MAX: u16 = 4095;

    fn twelve_bit_as_sixteen(code: u16) -> u16 {
        let max = u32::from(TWELVE_BIT_MAX);
        ((u32::from(code) * u32::from(u16::MAX) + max / 2) / max) as u16
    }

    #[test]
    fn a_rec709_source_comes_back_unchanged() {
        let transform = Rec709Transform::from_space(ColourSpace::Rec709).unwrap();
        for codes in [
            [0u16, 0, 0],
            [1, 2, 3],
            [255, 512, 1023],
            [2048, 2048, 2048],
            [4095, 0, 4095],
            [3000, 1500, 750],
            [4095, 4095, 4095],
        ] {
            let source = codes.map(twelve_bit_as_sixteen);
            assert_eq!(
                transform.pixel(source, TWELVE_BIT_MAX),
                codes,
                "{codes:?} has to survive the identity exactly"
            );
        }
    }

    #[test]
    fn p3_red_clips_to_the_rec709_gamut() {
        let transform = Rec709Transform::from_space(ColourSpace::P3).unwrap();
        let red = transform.pixel([u16::MAX, 0, 0], TWELVE_BIT_MAX);
        assert!(red[0] > 4000, "P3 red stays red: {red:?}");
        assert_eq!(
            [red[1], red[2]],
            [0, 0],
            "P3 red is outside Rec.709, so green and blue clip: {red:?}"
        );
    }

    #[test]
    fn a_rec2020_grey_ramp_stays_grey() {
        let transform = Rec709Transform::from_space(ColourSpace::Rec2020).unwrap();
        for grey in [0u16, 1024, 2048, 3072, 4095] {
            let source = twelve_bit_as_sixteen(grey);
            let converted = transform.pixel([source; 3], TWELVE_BIT_MAX);
            let spread = converted.iter().max().unwrap() - converted.iter().min().unwrap();
            assert!(spread <= 1, "grey {grey} came out {converted:?}");
        }
        assert_eq!(
            transform.pixel([u16::MAX; 3], TWELVE_BIT_MAX),
            [TWELVE_BIT_MAX; 3],
            "Rec.2020 white and Rec.709 white are the same white"
        );
    }

    // SMPTE RP 431-2 P3-DCI primaries with the DCI white point, gamma 2.6.
    const P3_DCI_TO_XYZ: [[f64; 3]; 3] = [
        [0.4451698, 0.2771344, 0.1722827],
        [0.2094917, 0.7215952, 0.0689131],
        [0.0, 0.0470606, 0.9073747],
    ];
    // ITU-R BT.2020 primaries with D65, gamma 2.4.
    const REC2020_TO_XYZ: [[f64; 3]; 3] = [
        [0.6369580, 0.1446169, 0.1688810],
        [0.2627002, 0.6779981, 0.0593017],
        [0.0, 0.0280727, 1.0609851],
    ];
    // The published Display P3 matrix: the same P3 primaries with D65, gamma 2.2.
    const P3_D65_TO_XYZ: [[f64; 3]; 3] = [
        [0.4865709, 0.2656677, 0.1982173],
        [0.2289746, 0.6917385, 0.0792869],
        [0.0, 0.0451134, 1.0439444],
    ];
    // The published sRGB inverse, against the one the transform computes itself.
    const XYZ_TO_LINEAR_REC709: [[f64; 3]; 3] = [
        [3.2404542, -1.5371385, -0.4985314],
        [-0.9692660, 1.8760108, 0.0415560],
        [0.0556434, -0.2040259, 1.0572252],
    ];

    fn expected_rec709_12bit(rgb: [u16; 3], source_to_xyz: [[f64; 3]; 3], gamma: f64) -> [u16; 3] {
        let linear: Vec<f64> = rgb
            .iter()
            .map(|&v| (v as f64 / 65535.0).powf(gamma))
            .collect();
        let xyz: Vec<f64> = source_to_xyz
            .iter()
            .map(|row| row[0] * linear[0] + row[1] * linear[1] + row[2] * linear[2])
            .collect();
        let mut out = [0u16; 3];
        for (i, row) in XYZ_TO_LINEAR_REC709.iter().enumerate() {
            let value = row[0] * xyz[0] + row[1] * xyz[1] + row[2] * xyz[2];
            out[i] =
                (value.clamp(0.0, 1.0).powf(1.0 / 2.2) * f64::from(TWELVE_BIT_MAX)).round() as u16;
        }
        out
    }

    #[test]
    fn a_wide_gamut_source_matches_the_published_matrices() {
        for (space, source_to_xyz, gamma) in [
            (ColourSpace::P3, P3_DCI_TO_XYZ, 2.6),
            (ColourSpace::P3D65, P3_D65_TO_XYZ, 2.2),
            (ColourSpace::Rec2020, REC2020_TO_XYZ, 2.4),
        ] {
            let transform = Rec709Transform::from_space(space).unwrap();
            for rgb in [
                [32768u16, 32768, 32768],
                [20000, 40000, 30000],
                [50000, 30000, 10000],
                [65535, 65535, 65535],
            ] {
                let got = transform.pixel(rgb, TWELVE_BIT_MAX);
                let want = expected_rec709_12bit(rgb, source_to_xyz, gamma);
                for i in 0..3 {
                    let off = (i32::from(got[i]) - i32::from(want[i])).abs();
                    assert!(off <= 2, "{space:?} {rgb:?}: got {got:?} want {want:?}");
                }
            }
        }
    }

    #[test]
    fn p3_d65_white_lands_on_rec709_white_and_its_red_clips() {
        let transform = Rec709Transform::from_space(ColourSpace::P3D65).unwrap();
        let white = transform.pixel([u16::MAX; 3], TWELVE_BIT_MAX);
        for code in white {
            let off = i32::from(TWELVE_BIT_MAX) - i32::from(code);
            assert!(off.abs() <= 1, "P3-D65 white came out {white:?}");
        }
        let dci_white = Rec709Transform::from_space(ColourSpace::P3)
            .unwrap()
            .pixel([u16::MAX; 3], TWELVE_BIT_MAX);
        assert_ne!(
            dci_white, white,
            "the DCI white point is not D65, so P3 white must not be neutral"
        );

        let red = transform.pixel([u16::MAX, 0, 0], TWELVE_BIT_MAX);
        assert!(red[0] > 4000, "P3-D65 red stays red: {red:?}");
        assert_eq!(
            [red[1], red[2]],
            [0, 0],
            "P3 red is outside Rec.709, so green and blue clip: {red:?}"
        );
    }

    #[test]
    fn a_source_with_no_rec709_matrix_is_refused_by_name() {
        let xyz = Rec709Transform::from_space(ColourSpace::Xyz).unwrap_err();
        assert!(xyz.contains("X'Y'Z'"), "{xyz}");
        for space in [ColourSpace::Aces, ColourSpace::AcesCg] {
            let refused = Rec709Transform::from_space(space).unwrap_err();
            assert!(refused.contains(&format!("{space:?}")), "{refused}");
        }
    }

    #[test]
    fn a_frame_converts_pixel_by_pixel_in_either_byte_order() {
        let transform = Rec709Transform::from_space(ColourSpace::P3).unwrap();
        let pixels = [[60000u16, 12000, 3000], [140, 65535, 20000]];
        for order in [SampleOrder::Little, SampleOrder::Big] {
            let mut buf = Vec::new();
            for pixel in pixels {
                for channel in pixel {
                    let bytes = match order {
                        SampleOrder::Big => channel.to_be_bytes(),
                        SampleOrder::Little => channel.to_le_bytes(),
                    };
                    buf.extend_from_slice(&bytes);
                }
            }
            transform.frame_rgb48_inplace(&mut buf, order);
            for (index, pixel) in pixels.iter().enumerate() {
                let want = transform.pixel(*pixel, u16::MAX);
                for (channel, want_code) in want.iter().enumerate() {
                    let at = index * 6 + channel * 2;
                    let got = match order {
                        SampleOrder::Big => u16::from_be_bytes([buf[at], buf[at + 1]]),
                        SampleOrder::Little => u16::from_le_bytes([buf[at], buf[at + 1]]),
                    };
                    assert_eq!(got, *want_code, "{order:?} pixel {index} channel {channel}");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests_hdr_dcdm {
    use super::*;

    const ADDENDUM_REFERENCE_WHITE_CODES: [u16; 3] = [2524, 2546, 2583];
    const ADDENDUM_MINIMUM_BLACK_CODES: [u16; 3] = [60, 62, 65];
    const TWELVE_BIT_MAX_CODE: u16 = 4095;

    fn pq_code(nits: f64) -> u16 {
        (0.5 + f64::from(u16::MAX) * pq_signal_from_nits(nits)).floor() as u16
    }

    // no volume fitting, which is what the addendum publishes its reference values from
    fn direct_encode(nits: f64) -> [u16; 3] {
        let [x, y] = D65_CHROMATICITY;
        [nits * x / y, nits, nits * (1.0 - x - y) / y].map(|value| {
            (0.5 + f64::from(TWELVE_BIT_MAX_CODE) * pq_signal_from_nits(value)).floor() as u16
        })
    }

    #[test]
    fn hdr_dcdm_white_at_the_addendum_reference_is_2524_2546_2583() {
        let code = pq_code(DCI_HDR_REFERENCE_WHITE_NITS);
        for source in [HdrSource::PqP3D65, HdrSource::Hdr10] {
            let transform =
                HdrDcdmTransform::new(source, DCI_HDR_REFERENCE_WHITE_NITS as f32).unwrap();
            assert_eq!(
                transform.pixel([code; 3], TWELVE_BIT_MAX_CODE),
                ADDENDUM_REFERENCE_WHITE_CODES,
                "{source:?} white at {DCI_HDR_REFERENCE_WHITE_NITS} cd/m²"
            );
        }
    }

    #[test]
    fn hdr_dcdm_black_at_the_addendum_floor_is_60_62_65() {
        let code = pq_code(DCI_HDR_MINIMUM_BLACK_NITS);
        for source in [HdrSource::PqP3D65, HdrSource::Hdr10] {
            let transform =
                HdrDcdmTransform::new(source, DCI_HDR_REFERENCE_WHITE_NITS as f32).unwrap();
            assert_eq!(
                transform.pixel([code; 3], TWELVE_BIT_MAX_CODE),
                ADDENDUM_MINIMUM_BLACK_CODES,
                "{source:?} white at {DCI_HDR_MINIMUM_BLACK_NITS} cd/m²"
            );
        }
    }

    #[test]
    fn the_sixteen_bit_code_table_agrees_with_the_pq_formula() {
        const STEPS_PER_DOUBLING: i32 = 64;
        let codes = SixteenBitPqCodes::new();
        let mut checked = vec![0.0, -1.0, f64::NAN, 1e-9, PQ_PEAK_NITS, 3.0 * PQ_PEAK_NITS];
        for lowest in &codes.lowest_nits_of_code[1..] {
            checked.extend([*lowest, lowest.next_down(), lowest.next_up()]);
        }
        checked.extend(
            (-30 * STEPS_PER_DOUBLING..=15 * STEPS_PER_DOUBLING)
                .map(|step| 2f64.powf(f64::from(step) / f64::from(STEPS_PER_DOUBLING))),
        );
        for nits in checked {
            assert_eq!(
                codes.code(nits),
                pq_code_from_nits(nits, u16::MAX),
                "{nits} cd/m²"
            );
        }
    }

    #[test]
    fn a_frame_with_repeated_pixels_converts_each_pixel_like_a_lone_one() {
        const GREY: [u16; 3] = [30000; 3];
        const BLACK: [u16; 3] = [0; 3];
        let pixels = [BLACK, BLACK, GREY, BLACK, GREY, GREY];
        let transform =
            HdrDcdmTransform::new(HdrSource::Hdr10, HdrSource::DEFAULT_PEAK_NITS).unwrap();

        let mut frame: Vec<u8> = pixels
            .iter()
            .flatten()
            .flat_map(|code| code.to_be_bytes())
            .collect();
        transform.frame_rgb48_inplace(&mut frame, SampleOrder::Big);

        let converted: Vec<u16> = frame
            .as_chunks::<2>()
            .0
            .iter()
            .map(|bytes| u16::from_be_bytes(*bytes))
            .collect();
        let expected: Vec<u16> = pixels
            .iter()
            .flat_map(|rgb| transform.pixel(*rgb, u16::MAX))
            .collect();
        assert_eq!(converted, expected);
        assert_ne!(
            transform.pixel(BLACK, u16::MAX),
            transform.pixel(GREY, u16::MAX)
        );
    }

    #[test]
    fn hdr10_white_above_the_volume_rolls_off_to_the_peak() {
        let peak = f64::from(HdrSource::DEFAULT_PEAK_NITS);
        let transform =
            HdrDcdmTransform::new(HdrSource::Hdr10, HdrSource::DEFAULT_PEAK_NITS).unwrap();
        assert_eq!(
            transform.pixel([pq_code(peak); 3], TWELVE_BIT_MAX_CODE),
            ADDENDUM_REFERENCE_WHITE_CODES,
            "a {peak} cd/m² grade's own peak lands on the volume's reference white"
        );
    }

    #[test]
    fn content_under_the_knee_is_unchanged() {
        const GRADED_NITS: f64 = 100.0;
        let transform =
            HdrDcdmTransform::new(HdrSource::Hdr10, HdrSource::DEFAULT_PEAK_NITS).unwrap();
        assert_eq!(
            transform.pixel([pq_code(GRADED_NITS); 3], TWELVE_BIT_MAX_CODE),
            direct_encode(GRADED_NITS),
            "{GRADED_NITS} cd/m² is inside the volume, so the roll-off must not move it"
        );
    }

    #[test]
    fn a_bt2020_green_outside_p3_is_clipped_into_the_volume() {
        const GREEN_NITS: f64 = 100.0;
        let transform =
            HdrDcdmTransform::new(HdrSource::Hdr10, HdrSource::DEFAULT_PEAK_NITS).unwrap();
        let bt2020_to_xyz = rgb_to_xyz_matrix_f64(BT2020_PRIMARIES, D65_CHROMATICITY);
        let green = pq_code(GREEN_NITS / bt2020_to_xyz[1][1]);
        let codes = transform.pixel([0, green, 0], TWELVE_BIT_MAX_CODE);

        let xyz =
            codes.map(|code| nits_from_pq_signal(f64::from(code) / f64::from(TWELVE_BIT_MAX_CODE)));
        let p3d65_to_xyz = rgb_to_xyz_matrix_f64(P3_PRIMARIES, D65_CHROMATICITY);
        let p3 = multiply_matrix(&inverse_matrix(&p3d65_to_xyz), xyz);
        for (channel, value) in p3.iter().enumerate() {
            assert!(
                *value >= -0.5 && *value <= DCI_HDR_REFERENCE_WHITE_NITS + 0.5,
                "channel {channel} of {p3:?} left the DCI HDR colour volume"
            );
        }
    }

    #[test]
    fn hlg_reference_white_lands_near_203_nits() {
        const HLG_REFERENCE_WHITE_SIGNAL: f64 = 0.75;
        const BT2408_REFERENCE_WHITE_NITS: f64 = 203.0;
        let transform =
            HdrDcdmTransform::new(HdrSource::Hlg, HdrSource::DEFAULT_PEAK_NITS).unwrap();
        let code = (f64::from(u16::MAX) * HLG_REFERENCE_WHITE_SIGNAL).round() as u16;
        let display = transform.display_linear([code; 3]);
        for value in display {
            assert!(
                (value - BT2408_REFERENCE_WHITE_NITS).abs() < 1.0,
                "the 75% HLG signal decoded to {value} cd/m², not about \
                 {BT2408_REFERENCE_WHITE_NITS}"
            );
        }
    }

    #[test]
    fn hdr_source_parses_its_names_and_refuses_others() {
        assert_eq!(HdrSource::parse("hdr10"), Some(HdrSource::Hdr10));
        assert_eq!(HdrSource::parse("PQ-BT2020"), Some(HdrSource::Hdr10));
        assert_eq!(HdrSource::parse("hlg"), Some(HdrSource::Hlg));
        assert_eq!(HdrSource::parse(" hlg-bt2020 "), Some(HdrSource::Hlg));
        assert_eq!(HdrSource::parse("pq-p3d65"), Some(HdrSource::PqP3D65));
        for name in ["", "hdr", "pq", "rec709", "dolbyvision", "hlg2020"] {
            assert_eq!(HdrSource::parse(name), None, "{name}");
        }
    }

    #[test]
    fn a_source_peak_below_the_volume_floor_is_refused() {
        let err = HdrDcdmTransform::new(HdrSource::Hdr10, 0.0).unwrap_err();
        assert!(err.contains("cd/m²"), "{err}");
        assert!(HdrDcdmTransform::new(HdrSource::Hdr10, f32::NAN).is_err());
    }
}
