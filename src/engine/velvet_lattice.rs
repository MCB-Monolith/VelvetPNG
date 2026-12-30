//! Shared Discrete-Lattice Mask-Adaptive DPCM Engine (`VelvetLattice`).
//!
//! Operates in continuous 8-bit truecolor (`Gray8`, `GrayAlpha8`, `Rgb8`, `Rgba8`) without
//! palette quantization, keeping scanline residuals on shared discrete integer lattices so
//! Huffman coding shrinks dramatically without injecting excess high-frequency grain:
//!
//! - **`q = 1..=35` (`Archival` = `25`)**: `2Z` even-residual lattice (`strict MaxE <= 1`) with
//!   fast top-2 per-row adaptive PNG filter selection (5-filter SAD pre-screen followed by
//!   running-entropy scoring) and frequency-guided midpoint tie-breaking. For `q < 25`, sharp
//!   details below `edge_t` remain bit-exact lossless (`q_edge = 1`).
//! - **`q = 36..=65` (`Balanced` = `50`)**: `3Z` residual lattice (`strict MaxE <= 1`) with
//!   isotropic `Average` filtering (`Sub` on row `0`). For `q < 50`, sharp details below
//!   `edge_t` remain bit-exact lossless (`q_edge = 1`).
//! - **`q = 66..=100` (`Compact` = `80`)**: Nested dyadic `4Z ⊂ 2Z` residual lattice
//!   (`strict MaxE <= 2`, smooth deadzone `dz_smooth = 2.1`) with `Average` filtering,
//!   tightening mid-textures, sharp details (`m < 0.30`), and deep shadows (`luma < 45`) to
//!   the nested `2Z` sub-lattice (`MaxE <= 1` on mid-textures/details and on nonzero shadow
//!   steps; smooth shadows still allow `±2 -> 0` deadzone snapping up to `floor(dz_smooth)`).
//! - **Lossless 1D row bypass**: On `y >= 1`, exact duplicate rows emit `Up` (all zeros) and
//!   horizontally constant rows emit `Paeth` (when `prev_row` is also horizontally constant)
//!   or `Sub` (fallback when `prev_row` varies horizontally).
//! - **Alpha & cutout-boundary protection**: Strictly pins `alpha == 0`, `alpha == 255`,
//!   hidden RGB under `alpha == 0`, and non-transparent (`a > 0`) RGB pixels bordering `alpha == 0`
//!   (`left`, `up`, and `up_left` under `Paeth`). On non-bypass rows, semi-transparent alpha
//!   (`1..=254`) snaps onto `2Z` (`strict MaxE <= 1`, clamped to `1..=254`, `freq_tie = false`)
//!   without consulting RGB luminance or shared RGB symbol frequencies (`q < 25` and `36..=49`
//!   still consult `VisualMask` `edge_t`, and 1D lossless bypass checks full-row RGB+A).

use crate::config::PixelLayout;
use crate::engine::{EngineOutput, compute_zero_residual_pct};
use crate::filter::{PngFilter, predict_byte};
use crate::mask::VisualMask;

#[cfg(feature = "parallel")]
use rayon::prelude::*;

#[cfg(feature = "parallel")]
const MIN_PARALLEL_PIXELS: usize = 65_536;

/// Per-row PNG scanline filter selection strategy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterMode {
    /// Fixed `Average` on `y >= 1` (`Sub` on row `0`).
    Average,
    /// Lossless 5-filter SAD pre-screen keeping the top 2 candidates per row,
    /// scored by running symbol entropy.
    Top2,
}

/// Discrete lattice parameters derived from `quality: 1..=100`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VelvetLatticeParams {
    /// Scanline filter selection strategy.
    pub filter_mode: FilterMode,
    /// Residual lattice step in smooth regions (`m >= mid_t`).
    pub q_smooth: i32,
    /// Residual lattice step in mid-texture regions (`edge_t <= m < mid_t`).
    pub q_mid: i32,
    /// Residual lattice step on sharp edges/microtextures (`m < edge_t`).
    pub q_edge: i32,
    /// VisualMask threshold below which `q_edge` applies.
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
    /// Map `quality` in `1..=100` onto discrete nested residual lattice parameters.
    pub fn from_quality(quality: u8) -> Self {
        let q = quality.clamp(1, 100);
        if q <= 35 {
            let edge_t = if q < 25 {
                0.85 * ((25 - q) as f32 / 24.0)
            } else {
                0.0
            };
            Self {
                filter_mode: FilterMode::Top2,
                q_smooth: 2,
                q_mid: 2,
                q_edge: if q < 25 { 1 } else { 2 },
                edge_t,
                mid_t: 1.0,
                dz_smooth: 0.0,
                shadow_luma: 0.0,
                q_shadow: 2,
                freq_tie: true,
                max_err: 1,
            }
        } else if q <= 65 {
            let edge_t = if q < 50 {
                0.30 * ((50 - q) as f32 / 14.0)
            } else {
                0.0
            };
            Self {
                filter_mode: FilterMode::Average,
                q_smooth: 3,
                q_mid: 3,
                q_edge: if q < 50 { 1 } else { 3 },
                edge_t,
                mid_t: 1.0,
                dz_smooth: 0.0,
                shadow_luma: 0.0,
                q_shadow: 3,
                freq_tie: false,
                max_err: 1,
            }
        } else {
            let mid_t = if q <= 80 {
                let t = (q - 66) as f32 / 14.0;
                0.85 + (0.55 - 0.85) * t
            } else {
                let t = (q - 80) as f32 / 20.0;
                (0.55 + (0.30 - 0.55) * t).max(0.30)
            };
            Self {
                filter_mode: FilterMode::Average,
                q_smooth: 4,
                q_mid: 2,
                q_edge: 2,
                edge_t: 0.30,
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

#[inline]
fn prescreen_row(row: &[u8], prev: Option<&[u8]>, w: usize, bpp: usize) -> [u8; 2] {
    // On row 0 (`up = ul = 0`), `Up == None` and `Paeth == Sub`; only evaluate distinct filters.
    let candidates: &[usize] = if prev.is_some() {
        &[0, 1, 2, 3, 4]
    } else {
        &[0, 1, 3]
    };
    let mut sad = [0u64; 5];
    for x in 0..w {
        let base = x * bpp;
        for c in 0..bpp {
            let off = base + c;
            let cur = row[off];
            let left = if x > 0 { row[off - bpp] } else { 0 };
            let (up, ul) = match prev {
                Some(pr) => (pr[off], if x > 0 { pr[off - bpp] } else { 0 }),
                None => (0, 0),
            };
            for &fi in candidates {
                let pred = predict_byte(PngFilter::ALL[fi], left, up, ul);
                sad[fi] += (cur.wrapping_sub(pred) as i8).unsigned_abs() as u64;
            }
        }
    }
    let mut best_i = candidates[0];
    let mut sec_i = candidates[1];
    if sad[sec_i] < sad[best_i] {
        std::mem::swap(&mut best_i, &mut sec_i);
    }
    for &i in &candidates[2..] {
        if sad[i] < sad[best_i] {
            sec_i = best_i;
            best_i = i;
        } else if sad[i] < sad[sec_i] {
            sec_i = i;
        }
    }
    [best_i as u8, sec_i as u8]
}

fn prescreen_top2_filters(
    pixels: &[u8],
    w: usize,
    h: usize,
    bpp: usize,
    allow_parallel: bool,
) -> Vec<[u8; 2]> {
    let row_bytes = w * bpp;
    let mut top2 = vec![[PngFilter::Average as u8, PngFilter::Paeth as u8]; h];

    #[cfg(feature = "parallel")]
    if allow_parallel && w.saturating_mul(h) >= MIN_PARALLEL_PIXELS {
        top2.par_iter_mut().enumerate().for_each(|(y, slot)| {
            let row = &pixels[y * row_bytes..(y + 1) * row_bytes];
            let prev = if y > 0 {
                Some(&pixels[(y - 1) * row_bytes..y * row_bytes])
            } else {
                None
            };
            *slot = prescreen_row(row, prev, w, bpp);
        });
        return top2;
    }

    let _ = allow_parallel;
    for (y, slot) in top2.iter_mut().enumerate() {
        let row = &pixels[y * row_bytes..(y + 1) * row_bytes];
        let prev = if y > 0 {
            Some(&pixels[(y - 1) * row_bytes..y * row_bytes])
        } else {
            None
        };
        *slot = prescreen_row(row, prev, w, bpp);
    }
    top2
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

#[derive(Clone)]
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

#[inline]
fn row_entropy_cost(base_freq: &[u32; 256], row_freq: &[u32; 256], total_after: u64) -> f64 {
    let total_f = total_after.max(1) as f64;
    let mut bits = 0.0f64;
    for s in 0..256 {
        let d = row_freq[s];
        if d > 0 {
            let f = (base_freq[s] as u64 + d as u64) as f64;
            bits += d as f64 * (total_f / f).log2();
        }
    }
    bits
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
    score_entropy: bool,
    out: &mut RowBuf,
) -> f64 {
    let alpha_ch = bpp - 1;
    if score_entropy || params.freq_tie {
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
                || orig_prev.is_some_and(|op| {
                    op[base + alpha_ch] == 0
                        || (filter == PngFilter::Paeth
                            && x > 0
                            && op[base - bpp + alpha_ch] == 0)
                }));

        for ch in 0..bpp {
            let off = base + ch;
            let o = orig_row[off] as i32;
            let left = if x > 0 { out.pixels[off - bpp] } else { 0 };
            let (up, ul) = if y > 0 {
                (
                    recon_prev[off],
                    if x > 0 { recon_prev[off - bpp] } else { 0 },
                )
            } else {
                (0, 0)
            };
            let pred = predict_byte(filter, left, up, ul) as i32;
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
            if score_entropy || params.freq_tie {
                out.row_freq[sym as usize] += 1;
            }
        }
    }

    if score_entropy {
        let total_after = (y as u64 + 1) * (w * bpp) as u64;
        row_entropy_cost(run_freq, &out.row_freq, total_after)
    } else {
        0.0
    }
}

/// Optimize an 8-bit pixel buffer using shared discrete residual lattices (`VelvetLattice`).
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
    optimize_internal(pixels, width, height, layout, quality, mask, true, true, progress)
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
    allow_parallel: bool,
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
    let use_top2 = params.filter_mode == FilterMode::Top2;

    let top2_filters = if use_top2 {
        prescreen_top2_filters(pixels, w, h, bpp, allow_parallel)
    } else {
        Vec::new()
    };

    let recon_len = h
        .checked_mul(row_bytes)
        .expect("reconstruction buffer size overflow usize");
    let mut recon = if keep_recon {
        vec![0u8; recon_len]
    } else {
        Vec::new()
    };
    let mut prev_row_buf = vec![0u8; row_bytes];
    let mut trial = if use_top2 {
        RowBuf::new(row_bytes)
    } else {
        RowBuf::new(0)
    };
    let mut best = RowBuf::new(row_bytes);
    let mut run_freq = [0u32; 256];
    let track_run_freq = use_top2 || params.freq_tie;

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
                if track_run_freq {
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
                        if track_run_freq {
                            run_freq[d as usize] = run_freq[d as usize].saturating_add(1);
                        }
                    }
                    filtered.resize(filtered.len() + (row_bytes - bpp), 0);
                } else {
                    filtered.push(PngFilter::Sub as u8);
                    filter_counts[PngFilter::Sub.as_usize()] += 1;
                    filtered.extend_from_slice(&orig_row[..bpp]);
                    if track_run_freq {
                        for &b in &orig_row[..bpp] {
                            run_freq[b as usize] = run_freq[b as usize].saturating_add(1);
                        }
                    }
                    filtered.resize(filtered.len() + (row_bytes - bpp), 0);
                }
                if track_run_freq {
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

        let best_f = if use_top2 {
            let candidates = &top2_filters[y];
            let mut best_cost = f64::MAX;
            let mut chosen = candidates[0];
            for &f_idx in candidates {
                let filter = PngFilter::ALL[f_idx as usize];
                let cost = encode_row_lattice(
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
                    true,
                    &mut trial,
                );
                if cost < best_cost {
                    best_cost = cost;
                    chosen = f_idx;
                    std::mem::swap(&mut best, &mut trial);
                }
            }
            chosen
        } else {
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
                false,
                &mut best,
            );
            filter as u8
        };

        if track_run_freq {
            for s in 0..256 {
                run_freq[s] = run_freq[s].saturating_add(best.row_freq[s]);
            }
        }
        filter_counts[best_f as usize] += 1;
        filtered.push(best_f);
        filtered.extend_from_slice(&best.filtered);

        if keep_recon {
            recon[y * row_bytes..(y + 1) * row_bytes].copy_from_slice(&best.pixels);
        } else {
            std::mem::swap(&mut prev_row_buf, &mut best.pixels);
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
