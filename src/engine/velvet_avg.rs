//! Isotropic Mask-Adaptive `Average`-DPCM (`VelvetAvg`).
//!
//! - Uses PNG `Average` (`(left + up) >> 1`) on every non-bypassed scanline `y >= 1` (`Sub` on
//!   row `0`, column `x == 0` pinned lossless so flat fills remain bit-exact). Equal `0.5`
//!   horizontal and `0.5` vertical error damping avoids directional column-locking streaks.
//! - Applies lossless per-row bypass on `y >= 1` when `orig_row == prev_row` (`Up`, all zeros)
//!   or when `orig_row` is horizontally constant (`Paeth` with column-0 delta + zeros when
//!   `prev_row` is also horizontally constant, otherwise `Sub` with column-0 raw pixel + zeros),
//!   preventing 1D vertical gradients, letterbox bars, and flat UI bands from inflating under `Average`.
//! - Falls back directly to lossless adaptive filtering when `width == 1` (since every pixel
//!   has `x == 0`, `Average` with virtual `a = 0` would inflate residuals without changing pixels).
//! - Modulates quantization step `q`, deadzone `dz`, and 2D feedback gain continuously via a
//!   single concave curve `ts = t^2` (`t = ((m - 0.15) / 0.85).clamp(0.0, 1.0)`) on top of
//!   [`VisualMask`]'s S-curve (avoiding double-smoothstep flattening across textured mid-zones).
//! - Applies 120°-phase-separated per-channel Interleaved Gradient Noise (IGN) threshold modulation
//!   in smooth regions (`+0.0`, `+1/3`, `+2/3` on the outer fractional phase for R, G, and B) to
//!   eliminate lockstep RGB luminance spikes while dissolving faint contour rings into fine grain.
//! - Applies Weber-aware shadow protection (`wf = 0.60 + 0.40 * (luma / 55).clamp(0, 1)` scaling
//!   `q` and `dz`, and fading dither linearly across `luma = 0..45`) so dark shadows do not suffer
//!   high-contrast isolated single-pixel dots.
//! - Uses symmetric zero-centered deadzone quantization (`|o - pred + noise + eff_sd * e_prev| <= dz -> 0`)
//!   with monotonic mask-scaled 2D isotropic leaky error feedback (`eff_sd = sd_gain * ts^2`,
//!   `0.5 * (acc_left + acc_up)` on `y >= 1`, 1D `acc_left` on `y == 0`) active for `q >= 26`
//!   (`sd_gain > 0.0`), paired with a strict `max_e_clamp` to bound per-channel error.
//! - Shares a single quantized RGB residual `quantize_deadzone(avg, q, dz)` (sign and magnitude)
//!   with smooth luminance and mask spread-tolerance ramps (`((luma - 50) / 40).clamp(0, 1)` and
//!   `((m - 0.70) / 0.25).clamp(0, 1)`, `q >= 26`) whenever the 3-channel L∞ deviation from the
//!   mean stays within `local_couple` (up to `CHROMA_COUPLE_SPREAD = 1.25` LSB at `Balanced`–`Max`,
//!   peak-to-peak up to `2.50` LSB). Suppresses chromatic speckle in bright/mid smooth gradients
//!   without introducing white-dot luminance spikes in deep shadows, and keeps alpha strictly independent.
//! - Pins `alpha == 0`, `alpha == 255`, RGB under `alpha == 0`, and opaque RGB pixels directly
//!   adjacent (`left` or `up`) to `alpha == 0` so transparent cutout borders never quantize
//!   against zeroed or hidden neighbor RGB values.

use crate::config::PixelLayout;
use crate::engine::{EngineOutput, compute_zero_residual_pct};
use crate::filter::PngFilter;
use crate::mask::VisualMask;

/// Continuous perceptual parameters mapped from `quality: 1..=100`.
#[derive(Debug, Clone, Copy)]
pub struct VelvetAvgParams {
    /// Quantization step in smooth areas (`mask == 1.0`).
    pub q_smooth: f32,
    /// Quantization step on sharp edges/microtextures (`mask == 0.15`).
    pub q_edge: f32,
    /// Zero-residual deadzone half-width in smooth areas (`mask == 1.0`).
    pub dz_smooth: f32,
    /// Zero-residual deadzone half-width on sharp edges/microtextures (`mask == 0.15`).
    pub dz_edge: f32,
    /// IGN dither amplitude (in LSB) scaled by the smooth mask factor (and faded in deep shadows for color).
    pub dither_amp: f32,
    /// 2D isotropic leaky error-feedback gain (`0.0` disables feedback allocation/state).
    pub sd_gain: f32,
    /// Saturation bound for the rolling leaky error accumulator (in LSB).
    pub sd_cap: f32,
    /// Hard upper bound on absolute per-channel reconstruction error (rounded to integer LSB).
    pub max_err: f32,
}

#[derive(Clone, Copy)]
struct Knot {
    q: f32,
    q_smooth: f32,
    q_edge: f32,
    dz_smooth: f32,
    dz_edge: f32,
    dither_amp: f32,
    sd_gain: f32,
    sd_cap: f32,
    max_err: f32,
}

const SD_DECAY: f32 = 0.75;
/// Start of smooth [`VisualMask`] ramp where RGB chroma coupling fades in (`0.0` at `0.70`, `1.0` at `0.95`).
const CHROMA_COUPLE_MIN_MASK: f32 = 0.70;
const CHROMA_COUPLE_MASK_SPAN: f32 = 0.25;
/// Start of smooth luminance ramp where RGB chroma coupling fades in (`0.0` at `Y <= 50`, `1.0` at `Y >= 90`).
const CHROMA_COUPLE_MIN_LUMA: f32 = 50.0;
const CHROMA_COUPLE_LUMA_SPAN: f32 = 40.0;
/// Maximum deviation of any RGB residual from the 3-channel mean (in LSB) to couple rounding.
const CHROMA_COUPLE_SPREAD: f32 = 1.25;
/// Minimum Weber step/deadzone scale in deep shadows (`Y == 0`), ramping to `1.0` at `Y >= 55`.
const WEBER_SHADOW_FLOOR: f32 = 0.60;
const WEBER_SHADOW_KNEE: f32 = 55.0;
/// Luminance range (`0..45`) over which dither amplitude fades in to keep deep shadows quiet.
const SHADOW_DITHER_FADE: f32 = 45.0;

const KNOTS: [Knot; 5] = [
    Knot {
        q: 1.0,
        q_smooth: 1.5,
        q_edge: 1.0,
        dz_smooth: 0.5,
        dz_edge: 0.0,
        dither_amp: 0.25,
        sd_gain: 0.0,
        sd_cap: 0.0,
        max_err: 2.0,
    },
    // Archival (q = 25): near-transparent, feedback disabled to preserve flat-vignette savings.
    Knot {
        q: 25.0,
        q_smooth: 3.0,
        q_edge: 1.0,
        dz_smooth: 1.5,
        dz_edge: 0.0,
        dither_amp: 0.50,
        sd_gain: 0.0,
        sd_cap: 0.0,
        max_err: 2.0,
    },
    // Balanced (q = 50): mask-scaled 2D feedback (loop DC gain 1.00 in smooth areas, tapering
    // to 0.0 on edges via `ts^2`) counters deadzone shift without hurting detail/mid-texture.
    Knot {
        q: 50.0,
        q_smooth: 4.0,
        q_edge: 2.0,
        dz_smooth: 2.5,
        dz_edge: 0.5,
        dither_amp: 0.65,
        sd_gain: 0.25,
        sd_cap: 3.0,
        max_err: 2.0,
    },
    // Compact (q = 80): `q_smooth = 4.0` / `dz_smooth = 3.0` keeps step size tight against dark
    // shadow dots while preserving clear progression above Balanced (`dz_smooth = 2.5 -> 3.0`).
    Knot {
        q: 80.0,
        q_smooth: 4.0,
        q_edge: 2.0,
        dz_smooth: 3.0,
        dz_edge: 1.0,
        dither_amp: 0.70,
        sd_gain: 0.25,
        sd_cap: 4.0,
        max_err: 3.0,
    },
    // Maximum (q = 100): clear of integer-4 resonance (`4.5 ± 0.375`).
    Knot {
        q: 100.0,
        q_smooth: 6.0,
        q_edge: 4.0,
        dz_smooth: 4.5,
        dz_edge: 2.0,
        dither_amp: 0.75,
        sd_gain: 0.25,
        sd_cap: 5.0,
        max_err: 4.0,
    },
];

impl VelvetAvgParams {
    /// Piecewise-linearly interpolate continuous engine parameters from `quality` in `1..=100`.
    pub fn from_quality(quality: u8) -> Self {
        let q = quality.clamp(1, 100) as f32;
        let mut lo = KNOTS[0];
        let mut hi = KNOTS[KNOTS.len() - 1];
        for pair in KNOTS.windows(2) {
            if q <= pair[1].q {
                lo = pair[0];
                hi = pair[1];
                break;
            }
        }
        let t = if (hi.q - lo.q).abs() < f32::EPSILON {
            0.0
        } else {
            ((q - lo.q) / (hi.q - lo.q)).clamp(0.0, 1.0)
        };
        let lerp = |a: f32, b: f32| a + (b - a) * t;
        Self {
            q_smooth: lerp(lo.q_smooth, hi.q_smooth),
            q_edge: lerp(lo.q_edge, hi.q_edge),
            dz_smooth: lerp(lo.dz_smooth, hi.dz_smooth),
            dz_edge: lerp(lo.dz_edge, hi.dz_edge),
            dither_amp: lerp(lo.dither_amp, hi.dither_amp),
            sd_gain: lerp(lo.sd_gain, hi.sd_gain),
            sd_cap: lerp(lo.sd_cap, hi.sd_cap),
            max_err: lerp(lo.max_err, hi.max_err),
        }
    }
}

/// Deterministic Interleaved Gradient Noise centered in `[-0.5, 0.5]`.
#[inline]
fn interleaved_gradient_noise(x: usize, y: usize) -> f32 {
    let v = 52.982_918 * (0.067_110_56 * x as f32 + 0.005_837_15 * y as f32).fract();
    v.fract() - 0.5
}

/// 120°-phase-separated per-channel IGN on the outer fractional phase (`0`, `+1/3`, `+2/3`)
/// so R, G, and B are negatively correlated (`-1/3`) and never peak simultaneously above `0.33`.
#[inline]
fn interleaved_gradient_noise_ch(x: usize, y: usize, ch: usize) -> f32 {
    let v = 52.982_918 * (0.067_110_56 * x as f32 + 0.005_837_15 * y as f32).fract();
    let phase = match ch {
        0 => 0.0,
        1 => 1.0 / 3.0,
        2 => 2.0 / 3.0,
        _ => 0.0,
    };
    (v.fract() + phase).fract() - 0.5
}

/// Quantize a signed residual with a symmetric deadzone around `0`.
///
/// Values with `|x| <= dz` snap strictly to `0`. Larger values snap continuously to the
/// nearest non-zero multiple of `step.max(1.0)` (no discontinuous step-mode switch across
/// `quality = 1..=100`).
#[inline]
fn quantize_deadzone(x: f32, step: f32, dz: f32) -> i32 {
    let ax = x.abs();
    if ax <= dz {
        return 0;
    }
    let eff_step = step.max(1.0);
    let k = (ax / eff_step).round().max(1.0);
    let mag = (k * eff_step).round() as i32;
    if x < 0.0 { -mag } else { mag }
}

fn validate_inputs(
    pixels: &[u8],
    width: u32,
    height: u32,
    layout: PixelLayout,
    mask: &VisualMask,
) {
    let w = width as usize;
    let h = height as usize;
    let pixel_count = w.checked_mul(h).expect("image dimensions overflow usize");
    let expected_pixels = pixel_count
        .checked_mul(layout.channels())
        .expect("pixel buffer size overflow usize");
    assert_eq!(
        pixels.len(),
        expected_pixels,
        "pixel buffer length must match width * height * channels"
    );
    assert_eq!(
        (mask.width, mask.height),
        (width, height),
        "visual mask dimensions must match image dimensions"
    );
    assert_eq!(
        mask.tolerance_scale.len(),
        pixel_count,
        "visual mask length must match width * height"
    );
}

/// Optimize an 8-bit pixel buffer using isotropic mask-adaptive `Average`-DPCM.
///
/// When `quality == 0` or `width <= 1`, performs bit-exact lossless adaptive filtering.
pub fn optimize(
    pixels: &[u8],
    width: u32,
    height: u32,
    layout: PixelLayout,
    quality: u8,
    mask: &VisualMask,
    progress: &mut dyn FnMut(u32, u32),
) -> EngineOutput {
    optimize_internal(pixels, width, height, layout, quality, mask, true, progress)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn optimize_internal(
    pixels: &[u8],
    width: u32,
    height: u32,
    layout: PixelLayout,
    quality: u8,
    mask: &VisualMask,
    keep_recon: bool,
    progress: &mut dyn FnMut(u32, u32),
) -> EngineOutput {
    validate_inputs(pixels, width, height, layout, mask);
    let w = width as usize;
    let h = height as usize;
    let bpp = layout.channels();
    let row_bytes = w
        .checked_mul(bpp)
        .expect("row byte size overflow usize");

    // When `width <= 1`, every pixel has `x == 0` (pinned exact lossless), so delegate to
    // lossless adaptive filtering (`Up` on `y >= 1`) instead of `Average` with virtual `a = 0`.
    if quality == 0 || w <= 1 {
        let (filtered, filter_counts) =
            crate::filter::encode_lossless_filtered(pixels, width, height, layout);
        let zero_residual_pct = compute_zero_residual_pct(&filtered, row_bytes, h);
        progress(height, height);
        return EngineOutput {
            reconstructed: if keep_recon {
                pixels.to_vec()
            } else {
                Vec::new()
            },
            filtered,
            filter_counts,
            zero_residual_pct,
        };
    }

    let params = VelvetAvgParams::from_quality(quality);
    let use_sd = params.sd_gain > 0.0 && params.sd_cap > 0.0;
    // Ramp chroma-coupling threshold smoothly from 0.0 at Archival (q=25) to 1.25 at Balanced+
    // so Archival preserves ~50 dB fidelity and q=25->26 has no abrupt jump.
    let couple_spread = CHROMA_COUPLE_SPREAD * (params.sd_gain / KNOTS[2].sd_gain).clamp(0.0, 1.0);
    // Use `ceil()` (with small float tolerance) so integer clamp thresholds align cleanly with
    // preset knots (`Archival`/`Balanced` <= 2, `Compact` <= 3, `Max` <= 4). Note this produces
    // 1-LSB clamp steps at `q = 50 -> 51` (`2 -> 3`) and `q = 80 -> 81` (`3 -> 4`).
    let max_e_clamp = (params.max_err - 1e-4).ceil().max(1.0) as i32;
    let has_alpha = layout.has_alpha();
    let alpha_ch = bpp - 1;

    let recon_len = h
        .checked_mul(row_bytes)
        .expect("reconstruction buffer size overflow usize");
    let mut recon = if keep_recon {
        vec![0u8; recon_len]
    } else {
        Vec::new()
    };
    let mut prev_row_buf = vec![0u8; row_bytes];
    let mut curr_row_buf = vec![0u8; row_bytes];
    let mut acc_prev = if use_sd { vec![0.0f32; row_bytes] } else { Vec::new() };
    let mut acc_curr = if use_sd { vec![0.0f32; row_bytes] } else { Vec::new() };
    let filtered_cap = row_bytes
        .checked_add(1)
        .and_then(|s| s.checked_mul(h))
        .expect("filtered stream size overflow usize");
    let mut filtered = Vec::with_capacity(filtered_cap);
    let mut filter_counts = [0u32; 5];

    for y in 0..h {
        let orig_row = &pixels[y * row_bytes..(y + 1) * row_bytes];
        let prev_row: &[u8] = if keep_recon && y > 0 {
            &recon[(y - 1) * row_bytes..y * row_bytes]
        } else {
            &prev_row_buf
        };

        // Lossless 1D row bypass: prevents vertical gradients, letterbox bars, and repeated
        // scanlines from bloating or stalling under `Average` + dithering.
        if y > 0 {
            if orig_row == prev_row {
                filtered.push(PngFilter::Up as u8);
                filter_counts[PngFilter::Up.as_usize()] += 1;
                filtered.resize(filtered.len() + row_bytes, 0);
                if use_sd {
                    acc_curr.fill(0.0);
                    std::mem::swap(&mut acc_prev, &mut acc_curr);
                }
                if keep_recon {
                    recon[y * row_bytes..(y + 1) * row_bytes].copy_from_slice(orig_row);
                }
                progress((y + 1) as u32, height);
                continue;
            }
            if orig_row[bpp..] == orig_row[..row_bytes - bpp] {
                if prev_row[bpp..] == prev_row[..row_bytes - bpp] {
                    // Both rows are horizontally constant: `Paeth(0, prev, 0) == prev` at `x == 0`
                    // emits the small vertical delta, and `Paeth(curr, prev, prev) == curr` emits
                    // exact zeros for every `x >= 1`.
                    filtered.push(PngFilter::Paeth as u8);
                    filter_counts[PngFilter::Paeth.as_usize()] += 1;
                    for ch in 0..bpp {
                        filtered.push(orig_row[ch].wrapping_sub(prev_row[ch]));
                    }
                    filtered.resize(filtered.len() + (row_bytes - bpp), 0);
                } else {
                    // Current row is horizontally constant, but `prev_row` varies horizontally:
                    // `Paeth` would predict varying `prev_row[x]`, so fall back to `Sub` which
                    // depends only on `left` and stays bit-exact.
                    filtered.push(PngFilter::Sub as u8);
                    filter_counts[PngFilter::Sub.as_usize()] += 1;
                    filtered.extend_from_slice(&orig_row[..bpp]);
                    filtered.resize(filtered.len() + (row_bytes - bpp), 0);
                }
                if use_sd {
                    acc_curr.fill(0.0);
                    std::mem::swap(&mut acc_prev, &mut acc_curr);
                }
                if keep_recon {
                    recon[y * row_bytes..(y + 1) * row_bytes].copy_from_slice(orig_row);
                } else {
                    curr_row_buf.copy_from_slice(orig_row);
                    std::mem::swap(&mut prev_row_buf, &mut curr_row_buf);
                }
                progress((y + 1) as u32, height);
                continue;
            }
        }

        let filter = if y == 0 {
            PngFilter::Sub
        } else {
            PngFilter::Average
        };
        filtered.push(filter as u8);
        filter_counts[filter.as_usize()] += 1;

        let orig_prev = if y > 0 {
            Some(&pixels[(y - 1) * row_bytes..y * row_bytes])
        } else {
            None
        };

        for x in 0..w {
            let m = mask.at(x, y);
            let t = ((m - 0.15) / 0.85).clamp(0.0, 1.0);
            // Single concave curve on top of VisualMask's S-curve (avoids double-smoothstep
            // collapsing the 0.70..0.99 transition band onto the smooth ceiling).
            let ts = t * t;
            let base = x * bpp;
            let q_base = params.q_edge + (params.q_smooth - params.q_edge) * ts;
            let dz_base = params.dz_edge + (params.dz_smooth - params.dz_edge) * ts;
            let dither_base = params.dither_amp * ts;
            let base_mono_noise = if dither_base > 0.0 {
                interleaved_gradient_noise(x, y) * dither_base
            } else {
                0.0
            };
            let luma = if bpp >= 3 {
                0.299 * orig_row[base] as f32
                    + 0.587 * orig_row[base + 1] as f32
                    + 0.114 * orig_row[base + 2] as f32
            } else {
                orig_row[base] as f32
            };
            let weber = WEBER_SHADOW_FLOOR
                + (1.0 - WEBER_SHADOW_FLOOR) * (luma / WEBER_SHADOW_KNEE).clamp(0.0, 1.0);
            let q = q_base * weber;
            let dz = dz_base * weber;
            let shadow_fade = (luma / SHADOW_DITHER_FADE).clamp(0.0, 1.0);
            let local_dither = dither_base * shadow_fade;
            let mono_noise = base_mono_noise * shadow_fade;
            let eff_sd = params.sd_gain * ts * ts;
            let transparent = has_alpha && orig_row[base + alpha_ch] == 0;
            let borders_transparent = has_alpha
                && !transparent
                && ((x > 0 && orig_row[base - bpp + alpha_ch] == 0)
                    || orig_prev.is_some_and(|op| op[base + alpha_ch] == 0));

            let local_couple = if use_sd && couple_spread > 0.0 && bpp >= 3 {
                let luma_gate = ((luma - CHROMA_COUPLE_MIN_LUMA) / CHROMA_COUPLE_LUMA_SPAN)
                    .clamp(0.0, 1.0);
                let mask_gate = ((m - CHROMA_COUPLE_MIN_MASK) / CHROMA_COUPLE_MASK_SPAN)
                    .clamp(0.0, 1.0);
                couple_spread * luma_gate * mask_gate
            } else {
                0.0
            };

            // Cache predictor and feedback values for RGB when evaluating chroma coupling so they
            // are not recomputed in the per-channel loop below.
            let mut cached_pred = [0i32; 3];
            let mut cached_eprev = [0.0f32; 3];
            let mut has_cache = false;
            // Share one quantized RGB residual (sign and magnitude) in bright/mid smooth zones
            // when the residual-space L∞ deviation from the 3-channel mean stays within `local_couple`.
            let shared_rgb_r = if local_couple > 0.0
                && x > 0
                && !transparent
                && !borders_transparent
            {
                let mut xs = [0.0f32; 3];
                for ch in 0..3 {
                    let idx = base + ch;
                    let o = orig_row[idx] as i32;
                    let pred = if y == 0 {
                        curr_row_buf[idx - bpp] as i32
                    } else {
                        let a = curr_row_buf[idx - bpp] as i32;
                        let b = prev_row[idx] as i32;
                        (a + b) >> 1
                    };
                    let e_prev = if y > 0 {
                        0.5 * (acc_curr[idx - bpp] + acc_prev[idx])
                    } else {
                        acc_curr[idx - bpp]
                    };
                    cached_pred[ch] = pred;
                    cached_eprev[ch] = e_prev;
                    xs[ch] = (o - pred) as f32 + mono_noise + eff_sd * e_prev;
                }
                has_cache = true;
                let avg = (xs[0] + xs[1] + xs[2]) * (1.0 / 3.0);
                let spread = (xs[0] - avg)
                    .abs()
                    .max((xs[1] - avg).abs())
                    .max((xs[2] - avg).abs());
                if spread <= local_couple {
                    Some(quantize_deadzone(avg, q, dz))
                } else {
                    None
                }
            } else {
                None
            };

            for ch in 0..bpp {
                let idx = base + ch;
                let o = orig_row[idx] as i32;
                let pred = if has_cache && ch < 3 {
                    cached_pred[ch]
                } else if y == 0 {
                    if x > 0 {
                        curr_row_buf[idx - bpp] as i32
                    } else {
                        0
                    }
                } else {
                    let a = if x > 0 {
                        curr_row_buf[idx - bpp] as i32
                    } else {
                        0
                    };
                    let b = prev_row[idx] as i32;
                    (a + b) >> 1
                };

                let is_alpha = has_alpha && ch == alpha_ch;
                // Keep col 0 lossless (avoids propagating `a = 0` error across flat fills),
                // pin transparent pixels, and pin opaque RGB directly beside `alpha == 0`
                // so cutout edges never quantize against zeroed/hidden neighbor RGB.
                let (rec_i, track_sd) = if x == 0 || transparent || (!is_alpha && borders_transparent) {
                    (o, false)
                } else if is_alpha {
                    if o == 0 || o == 255 {
                        (o, false)
                    } else {
                        // Use un-Weber-scaled base parameters so RGB luminance never alters alpha.
                        let aq = q_base.min(2.0);
                        let adz = dz_base.min(0.5);
                        let r_raw = quantize_deadzone(
                            (o - pred) as f32 + base_mono_noise * 0.5,
                            aq,
                            adz,
                        );
                        ((pred + r_raw).clamp(1, 254), false)
                    }
                } else {
                    let e_prev = if has_cache && ch < 3 {
                        cached_eprev[ch]
                    } else if use_sd {
                        if y > 0 {
                            0.5 * (acc_curr[idx - bpp] + acc_prev[idx])
                        } else {
                            acc_curr[idx - bpp]
                        }
                    } else {
                        0.0
                    };
                    let r_raw = match shared_rgb_r {
                        Some(sr) => sr,
                        None => {
                            let ch_noise = if local_dither > 0.0 {
                                interleaved_gradient_noise_ch(x, y, ch) * local_dither
                            } else {
                                0.0
                            };
                            quantize_deadzone(
                                (o - pred) as f32 + ch_noise + eff_sd * e_prev,
                                q,
                                dz,
                            )
                        }
                    };
                    let mut cand = (pred + r_raw).clamp(0, 255);
                    if use_sd {
                        cand = cand.clamp((o - max_e_clamp).max(0), (o + max_e_clamp).min(255));
                        acc_curr[idx] =
                            (SD_DECAY * e_prev + (o - cand) as f32).clamp(-params.sd_cap, params.sd_cap);
                    }
                    (cand, true)
                };

                if use_sd && !track_sd {
                    acc_curr[idx] = 0.0;
                }
                let rec = rec_i as u8;
                curr_row_buf[idx] = rec;
                filtered.push(rec.wrapping_sub(pred as u8));
            }
        }

        if use_sd {
            std::mem::swap(&mut acc_prev, &mut acc_curr);
        }
        if keep_recon {
            recon[y * row_bytes..(y + 1) * row_bytes].copy_from_slice(&curr_row_buf);
        } else {
            std::mem::swap(&mut prev_row_buf, &mut curr_row_buf);
        }
        progress((y + 1) as u32, height);
    }

    let zero_residual_pct = compute_zero_residual_pct(&filtered, row_bytes, h);
    EngineOutput {
        reconstructed: recon,
        filtered,
        filter_counts,
        zero_residual_pct,
    }
}
