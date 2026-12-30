//! Isotropic Discrete-Lattice Mask-Adaptive `Average`-DPCM Engine (`VelvetLattice`).
//!
//! Operates in continuous 8-bit truecolor (`Gray8`, `GrayAlpha8`, `Rgb8`, `Rgba8`) without
//! palette quantization, combining strictly isotropic 2D PNG `Average` filtering (`Sub` on row `0`)
//! with shared discrete integer residual lattices and **always-active `VisualMask` detail
//! protection (`q_edge = 1`, `edge_t > 0.15`) across every lossy quality `1..=100`**:
//!
//! - **`q = 1..=35` (`Archival` = `25`)**: `2Z` even-residual lattice (`strict MaxE <= 1`,
//!   `freq_tie = true`). Sharp details below `edge_t` (`0.85` at `1` → `0.55` at `25` → `0.35`
//!   at `35`) stay bit-exact lossless (`q_edge = 1`).
//! - **`q = 36..=65` (`Balanced` = `50`)**: `3Z` residual lattice (`strict MaxE <= 1`). Sharp
//!   details below `edge_t` (`0.35` at `36` → `0.30` at `50` → `0.25` at `65`) stay bit-exact
//!   lossless (`q_edge = 1`).
//! - **`q = 66..=100` (`Compact` = `80`)**: Nested dyadic `4Z ⊂ 2Z ⊂ 1Z` residual lattice
//!   (`strict MaxE <= 2`, `dz_smooth = 2.1`, `shadow_luma = 45.0`, `q_shadow = 2`,
//!   `freq_tie = true`). Sharp details below `edge_t` (`0.25` at `66` → `0.22` at `80` → `0.18`
//!   at `100`) stay bit-exact lossless (`q_edge = 1`); mid-textures (`edge_t <= m < mid_t`,
//!   where `mid_t` ramps `0.85` at `66` → `0.55` at `80` → `0.35` at `100`) use `2Z` (`MaxE <= 1`);
//!   smooth deep shadows (`luma < 45 && m >= mid_t`) allow `±2 -> 0` deadzone zero-snapping up to
//!   `dz_cap = max(max_e, floor(dz_smooth))` while keeping `|r| >= 3` on `2Z` (`MaxE <= 1`).
//! - **Lossless 1D row bypass**: On `y >= 1`, exact duplicate rows emit `Up` (all zeros) and
//!   horizontally constant rows emit `Paeth` (when `prev_row` is also horizontally constant) or
//!   `Sub` (fallback when `prev_row` varies horizontally).
//! - **Alpha & cutout-boundary protection**: Strictly pins `x == 0`, `alpha == 0`, `alpha == 255`,
//!   hidden RGB under `alpha == 0`, and non-transparent (`a > 0`) RGB pixels bordering `alpha == 0`
//!   (`left` or `up`). On non-bypass rows, semi-transparent alpha (`1..=254`) snaps onto `2Z`
//!   (`clamp(1, 254)`, `dz_smooth = 0.0`, `freq_tie = false`, `MaxE <= 1`) without consulting RGB
//!   luminance or shared RGB symbol frequencies (it still consults `VisualMask` `edge_t` where
//!   `q_edge = 1`, and 1D lossless bypass checks full-row RGB+A equality/constancy).

use crate::config::PixelLayout;
use crate::engine::{EngineOutput, compute_zero_residual_pct};
use crate::filter::{PngFilter, predict_byte};
use crate::mask::VisualMask;

/// Discrete lattice parameters derived from `quality: 1..=100`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VelvetLatticeParams {
    /// Residual lattice step in smooth regions (`m >= mid_t`).
    pub q_smooth: i32,
    /// Residual lattice step in mid-texture regions (`edge_t <= m < mid_t`).
    pub q_mid: i32,
    /// Residual lattice step on sharp edges/microtextures (`m < edge_t`, always `1`).
    pub q_edge: i32,
    /// VisualMask threshold below which `q_edge` applies (strictly `> 0.15` for all `1..=100`).
    pub edge_t: f32,
    /// VisualMask threshold at or above which `q_smooth` applies.
    pub mid_t: f32,
    /// Zero-residual deadzone half-width applied on smooth pixels (`0.0` disables).
    pub dz_smooth: f32,
    /// Luminance threshold below which step is capped at `q_shadow` (`0.0` disables).
    pub shadow_luma: f32,
    /// Maximum lattice step permitted in deep shadows (`luma < shadow_luma`). Smooth-zone
    /// deadzone zero-snapping still permits up to `floor(dz_smooth)` error when `is_smooth` is true.
    pub q_shadow: i32,
    /// Break exact midpoint ties toward the higher-frequency (or smaller-magnitude) residual.
    pub freq_tie: bool,
    /// Worst-case per-channel reconstruction error bound (`(q_smooth / 2).max(dz_smooth.floor() as i32)`).
    pub max_err: i32,
}

impl VelvetLatticeParams {
    /// Map `quality` in `1..=100` onto monotonically non-increasing `edge_t` and discrete
    /// nested residual lattice parameters with active detail protection on every quality value.
    pub fn from_quality(quality: u8) -> Self {
        let q = quality.clamp(1, 100);
        if q <= 35 {
            // 0.85 (q=1) -> 0.55 (Archival q=25) -> 0.35 (q=35)
            let edge_t = if q <= 25 {
                0.85 + (0.55 - 0.85) * ((q - 1) as f32 / 24.0)
            } else {
                0.55 + (0.35 - 0.55) * ((q - 25) as f32 / 10.0)
            };
            Self {
                q_smooth: 2,
                q_mid: 2,
                q_edge: 1,
                edge_t,
                mid_t: 1.0,
                dz_smooth: 0.0,
                shadow_luma: 0.0,
                q_shadow: 2,
                freq_tie: true,
                max_err: 1,
            }
        } else if q <= 65 {
            // 0.35 (q=36) -> 0.30 (Balanced q=50) -> 0.25 (q=65)
            let edge_t = if q <= 50 {
                0.35 + (0.30 - 0.35) * ((q - 36) as f32 / 14.0)
            } else {
                0.30 + (0.25 - 0.30) * ((q - 50) as f32 / 15.0)
            };
            Self {
                q_smooth: 3,
                q_mid: 3,
                q_edge: 1,
                edge_t,
                mid_t: 1.0,
                dz_smooth: 0.0,
                shadow_luma: 0.0,
                q_shadow: 3,
                freq_tie: false,
                max_err: 1,
            }
        } else {
            // edge_t: 0.25 (q=66) -> 0.22 (Compact q=80) -> 0.18 (q=100)
            // mid_t:  0.85 (q=66) -> 0.55 (Compact q=80) -> 0.35 (q=100)
            let (edge_t, mid_t) = if q <= 80 {
                let t = (q - 66) as f32 / 14.0;
                (0.25 + (0.22 - 0.25) * t, 0.85 + (0.55 - 0.85) * t)
            } else {
                let t = (q - 80) as f32 / 20.0;
                (0.22 + (0.18 - 0.22) * t, 0.55 + (0.35 - 0.55) * t)
            };
            Self {
                q_smooth: 4,
                q_mid: 2,
                q_edge: 1,
                edge_t,
                mid_t,
                dz_smooth: 2.1,
                shadow_luma: 45.0,
                q_shadow: 2,
                freq_tie: true,
                max_err: 2,
            }
        }
    }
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

/// Snap `o` to the nearest residual lattice point `rec = pred + k * q` while enforcing
/// `0 <= rec <= 255` and `|rec - o| <= q / 2`, with two documented exceptions:
/// - When `is_smooth && dz_smooth > 0.0`, residuals within `dz_smooth` snap to `pred.clamp(0, 255)`
///   up to `dz_cap = (q / 2).max(dz_smooth.floor() as i32)` (suppressing `±2` speckle in smooth deep
///   shadows where `q = 2`; `q_shadow = 2` still keeps `|r| >= 3` on the `2Z` sub-lattice with `MaxE <= 1`).
/// - Near `0`/`255` boundaries, if neither adjacent lattice point stays within `[0, 255]` and
///   `|rec - o| <= q / 2`, `o` is returned unchanged (off-lattice lossless fallback).
#[inline]
#[allow(clippy::too_many_arguments)]
fn snap_lattice_strict(
    o: i32,
    pred: i32,
    q: i32,
    dz_smooth: f32,
    is_smooth: bool,
    freq_tie: bool,
    run_freq: &[u32; 256],
    row_freq: &[u32; 256],
) -> i32 {
    if q <= 1 {
        return o;
    }
    let max_e = q / 2;
    let r = o - pred;
    // Allow smooth deadzone zero-snapping up to `floor(dz_smooth)` even when `q_shadow = 2`
    // (eliminates `±2` residual speckle in dark smooth regions; `|r| >= 3` stays on `2Z`).
    if is_smooth && dz_smooth > 0.0 && (r.unsigned_abs() as f32) <= dz_smooth {
        let z = pred.clamp(0, 255);
        let dz_cap = max_e.max(dz_smooth.floor() as i32);
        if (z - o).abs() <= dz_cap {
            return z;
        }
    }

    let k_lo = r.div_euclid(q);
    let r_lo = k_lo * q;
    let r_hi = (k_lo + 1) * q;
    let rec_lo = pred + r_lo;
    let rec_hi = pred + r_hi;

    let ok_lo = (0..=255).contains(&rec_lo) && (rec_lo - o).abs() <= max_e;
    let ok_hi = (0..=255).contains(&rec_hi) && (rec_hi - o).abs() <= max_e;

    let chosen = match (ok_lo, ok_hi) {
        (true, false) => rec_lo,
        (false, true) => rec_hi,
        (false, false) => o,
        (true, true) => {
            let d_lo = (rec_lo - o).abs();
            let d_hi = (rec_hi - o).abs();
            if d_lo < d_hi {
                rec_lo
            } else if d_hi < d_lo {
                rec_hi
            } else if freq_tie {
                let s_lo = (rec_lo as u8).wrapping_sub(pred as u8) as usize;
                let s_hi = (rec_hi as u8).wrapping_sub(pred as u8) as usize;
                let f_lo = run_freq[s_lo] as u64 + row_freq[s_lo] as u64;
                let f_hi = run_freq[s_hi] as u64 + row_freq[s_hi] as u64;
                if f_lo > f_hi {
                    rec_lo
                } else if f_hi > f_lo {
                    rec_hi
                } else if r_lo.abs() <= r_hi.abs() {
                    rec_lo
                } else {
                    rec_hi
                }
            } else if r_lo.abs() <= r_hi.abs() {
                rec_lo
            } else {
                rec_hi
            }
        }
    };

    chosen.clamp((o - max_e).max(0), (o + max_e).min(255))
}

struct RowBuf {
    pixels: Vec<u8>,
    filtered: Vec<u8>,
    row_freq: [u32; 256],
}

impl RowBuf {
    fn new(row_bytes: usize) -> Self {
        Self {
            pixels: vec![0u8; row_bytes],
            filtered: vec![0u8; row_bytes],
            row_freq: [0u32; 256],
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn encode_row_lattice(
    filter: PngFilter,
    orig_row: &[u8],
    orig_prev: Option<&[u8]>,
    recon_prev: &[u8],
    run_freq: &[u32; 256],
    mask: &VisualMask,
    y: usize,
    w: usize,
    bpp: usize,
    has_alpha: bool,
    params: &VelvetLatticeParams,
    out: &mut RowBuf,
) {
    let alpha_ch = bpp - 1;
    if params.freq_tie {
        out.row_freq = [0u32; 256];
    }

    for x in 0..w {
        let m = mask.at(x, y);
        let base = x * bpp;
        let is_smooth = m >= params.mid_t;
        let base_q = if m < params.edge_t {
            params.q_edge
        } else if is_smooth {
            params.q_smooth
        } else {
            params.q_mid
        };
        let mut q = base_q;

        if params.shadow_luma > 0.0 {
            let luma = if bpp >= 3 {
                0.299 * orig_row[base] as f32
                    + 0.587 * orig_row[base + 1] as f32
                    + 0.114 * orig_row[base + 2] as f32
            } else {
                orig_row[base] as f32
            };
            if luma < params.shadow_luma {
                q = q.min(params.q_shadow);
            }
        }

        let transparent = has_alpha && orig_row[base + alpha_ch] == 0;
        let borders_transparent = has_alpha
            && !transparent
            && ((x > 0 && orig_row[base - bpp + alpha_ch] == 0)
                || orig_prev.is_some_and(|op| op[base + alpha_ch] == 0));

        for ch in 0..bpp {
            let off = base + ch;
            let o = orig_row[off] as i32;
            let left = if x > 0 { out.pixels[off - bpp] } else { 0 };
            let up = if y > 0 { recon_prev[off] } else { 0 };
            let pred = predict_byte(filter, left, up, 0) as i32;
            let is_alpha = has_alpha && ch == alpha_ch;

            let rec_i = if x == 0 || transparent || (!is_alpha && borders_transparent) {
                o
            } else if is_alpha {
                if o == 0 || o == 255 {
                    o
                } else {
                    // Semi-transparent alpha snaps independently onto `2Z` (`MaxE <= 1`),
                    // never consulting RGB luminance or shared RGB symbol frequencies.
                    let aq = base_q.min(2);
                    snap_lattice_strict(
                        o,
                        pred,
                        aq,
                        0.0,
                        false,
                        false,
                        run_freq,
                        &out.row_freq,
                    )
                    .clamp(1, 254)
                }
            } else if q <= 1 {
                o
            } else {
                snap_lattice_strict(
                    o,
                    pred,
                    q,
                    params.dz_smooth,
                    is_smooth,
                    params.freq_tie,
                    run_freq,
                    &out.row_freq,
                )
            };

            let rec = rec_i as u8;
            let sym = rec.wrapping_sub(pred as u8);
            out.pixels[off] = rec;
            out.filtered[off] = sym;
            if params.freq_tie {
                out.row_freq[sym as usize] += 1;
            }
        }
    }
}

/// Optimize an 8-bit pixel buffer using isotropic `Average` residual lattices (`VelvetLattice`).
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
    let row_bytes = w.checked_mul(bpp).expect("row byte size overflow usize");

    if quality == 0 || w <= 1 || h == 0 {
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

    let params = VelvetLatticeParams::from_quality(quality);
    let has_alpha = layout.has_alpha();

    let recon_len = h
        .checked_mul(row_bytes)
        .expect("reconstruction buffer size overflow usize");
    let mut recon = if keep_recon {
        vec![0u8; recon_len]
    } else {
        Vec::new()
    };
    let mut prev_row_buf = vec![0u8; row_bytes];
    let mut row_buf = RowBuf::new(row_bytes);
    let mut run_freq = [0u32; 256];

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

        // Lossless 1D row bypass: keeps repeated rows and horizontally constant rows bit-exact.
        if y > 0 {
            if orig_row == prev_row {
                filtered.push(PngFilter::Up as u8);
                filter_counts[PngFilter::Up.as_usize()] += 1;
                filtered.resize(filtered.len() + row_bytes, 0);
                if params.freq_tie {
                    run_freq[0] = run_freq[0].saturating_add(row_bytes as u32);
                }
                if keep_recon {
                    recon[y * row_bytes..(y + 1) * row_bytes].copy_from_slice(orig_row);
                }
                progress((y + 1) as u32, height);
                continue;
            }
            if orig_row[bpp..] == orig_row[..row_bytes - bpp] {
                if prev_row[bpp..] == prev_row[..row_bytes - bpp] {
                    filtered.push(PngFilter::Paeth as u8);
                    filter_counts[PngFilter::Paeth.as_usize()] += 1;
                    for ch in 0..bpp {
                        let d = orig_row[ch].wrapping_sub(prev_row[ch]);
                        filtered.push(d);
                        if params.freq_tie {
                            run_freq[d as usize] = run_freq[d as usize].saturating_add(1);
                        }
                    }
                    filtered.resize(filtered.len() + (row_bytes - bpp), 0);
                } else {
                    filtered.push(PngFilter::Sub as u8);
                    filter_counts[PngFilter::Sub.as_usize()] += 1;
                    filtered.extend_from_slice(&orig_row[..bpp]);
                    if params.freq_tie {
                        for &b in &orig_row[..bpp] {
                            run_freq[b as usize] = run_freq[b as usize].saturating_add(1);
                        }
                    }
                    filtered.resize(filtered.len() + (row_bytes - bpp), 0);
                }
                if params.freq_tie {
                    run_freq[0] = run_freq[0].saturating_add((row_bytes - bpp) as u32);
                }
                if keep_recon {
                    recon[y * row_bytes..(y + 1) * row_bytes].copy_from_slice(orig_row);
                } else {
                    prev_row_buf.copy_from_slice(orig_row);
                }
                progress((y + 1) as u32, height);
                continue;
            }
        }

        let orig_prev = if y > 0 {
            Some(&pixels[(y - 1) * row_bytes..y * row_bytes])
        } else {
            None
        };
        let filter = if y == 0 {
            PngFilter::Sub
        } else {
            PngFilter::Average
        };

        encode_row_lattice(
            filter,
            orig_row,
            orig_prev,
            prev_row,
            &run_freq,
            mask,
            y,
            w,
            bpp,
            has_alpha,
            &params,
            &mut row_buf,
        );

        if params.freq_tie {
            for s in 0..256 {
                run_freq[s] = run_freq[s].saturating_add(row_buf.row_freq[s]);
            }
        }
        filter_counts[filter.as_usize()] += 1;
        filtered.push(filter as u8);
        filtered.extend_from_slice(&row_buf.filtered);

        if keep_recon {
            recon[y * row_bytes..(y + 1) * row_bytes].copy_from_slice(&row_buf.pixels);
        } else {
            std::mem::swap(&mut prev_row_buf, &mut row_buf.pixels);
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
