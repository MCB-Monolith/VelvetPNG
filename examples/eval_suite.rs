//! Full end-to-end evaluation suite for VelvetPNG across all 4 presets and all 10 corpus archetypes.
//!
//! Prints the complete metric table and emits 200% zoomed side-by-side crops and 16x amplified
//! difference maps for every lossy preset on the key portrait/microtexture/bokeh archetypes.

#[path = "../tests/common/mod.rs"]
mod common;

use std::path::Path;

use velvetpng::codec::{clear_hidden_alpha_pixels, decode_png};
use velvetpng::metrics::compute_metrics;
use velvetpng::{OptimizeConfig, PixelLayout, Preset, optimize_png_bytes};

fn layout_of(ct: png::ColorType) -> PixelLayout {
    match ct {
        png::ColorType::Grayscale => PixelLayout::Gray8,
        png::ColorType::GrayscaleAlpha => PixelLayout::GrayAlpha8,
        png::ColorType::Rgb => PixelLayout::Rgb8,
        png::ColorType::Rgba => PixelLayout::Rgba8,
        _ => unreachable!(),
    }
}

fn expand_to_layout(pixels: &[u8], from: PixelLayout, to: PixelLayout) -> Vec<u8> {
    if from == to {
        return pixels.to_vec();
    }
    match (from, to) {
        (PixelLayout::Gray8, PixelLayout::Rgb8) => {
            let mut out = Vec::with_capacity(pixels.len() * 3);
            for &g in pixels {
                out.extend_from_slice(&[g, g, g]);
            }
            out
        }
        (PixelLayout::Gray8, PixelLayout::Rgba8) => {
            let mut out = Vec::with_capacity(pixels.len() * 4);
            for &g in pixels {
                out.extend_from_slice(&[g, g, g, 255]);
            }
            out
        }
        (PixelLayout::GrayAlpha8, PixelLayout::Rgba8) => {
            let mut out = Vec::with_capacity(pixels.len() * 2);
            for p in pixels.chunks_exact(2) {
                out.extend_from_slice(&[p[0], p[0], p[0], p[1]]);
            }
            out
        }
        (PixelLayout::Rgb8, PixelLayout::Rgba8) => {
            let mut out = Vec::with_capacity((pixels.len() / 3) * 4);
            for p in pixels.chunks_exact(3) {
                out.extend_from_slice(&[p[0], p[1], p[2], 255]);
            }
            out
        }
        (PixelLayout::Gray8, PixelLayout::GrayAlpha8) => {
            let mut out = Vec::with_capacity(pixels.len() * 2);
            for &g in pixels {
                out.extend_from_slice(&[g, 255]);
            }
            out
        }
        _ => pixels.to_vec(),
    }
}

fn max_row_bias_and_jump(orig: &[u8], opt: &[u8], w: usize, h: usize, ch: usize) -> (f64, i32) {
    if w == 0 || h == 0 || ch == 0 {
        return (0.0, 0);
    }
    let row_bytes = w.checked_mul(ch).expect("row_bytes overflow");
    let expected = row_bytes.checked_mul(h).expect("buffer len overflow");
    assert_eq!(orig.len(), expected, "orig length mismatch");
    assert_eq!(opt.len(), expected, "opt length mismatch");
    let mut max_row_bias = 0.0f64;
    let mut max_jump = 0i32;
    for y in 0..h {
        let mut row_sum = 0i64;
        for x in 0..w {
            for c in 0..ch {
                let i = y * row_bytes + x * ch + c;
                let e = opt[i] as i32 - orig[i] as i32;
                row_sum += e as i64;
                if x > 0 {
                    let j = (e - (opt[i - ch] as i32 - orig[i - ch] as i32)).abs();
                    if j > max_jump {
                        max_jump = j;
                    }
                }
                if y > 0 {
                    let j = (e - (opt[i - row_bytes] as i32 - orig[i - row_bytes] as i32)).abs();
                    if j > max_jump {
                        max_jump = j;
                    }
                }
            }
        }
        let rb = row_sum as f64 / row_bytes as f64;
        if rb.abs() > max_row_bias.abs() {
            max_row_bias = rb;
        }
    }
    (max_row_bias, max_jump)
}

#[derive(Default)]
struct ZoneAcc {
    px: usize,
    ch: usize,
    err_sum: u64,
    exact: usize,
    max_e: u8,
}

impl ZoneAcc {
    fn push(&mut self, ae: u8) {
        self.ch += 1;
        self.err_sum += ae as u64;
        if ae == 0 {
            self.exact += 1;
        }
        if ae > self.max_e {
            self.max_e = ae;
        }
    }

    fn mae(&self) -> f64 {
        if self.ch > 0 {
            self.err_sum as f64 / self.ch as f64
        } else {
            0.0
        }
    }

    fn exact_pct(&self) -> f64 {
        if self.ch > 0 {
            100.0 * self.exact as f64 / self.ch as f64
        } else {
            0.0
        }
    }
}

fn zone_split_stats(
    orig: &[u8],
    opt: &[u8],
    w: u32,
    h: u32,
    layout: PixelLayout,
) -> (ZoneAcc, ZoneAcc, ZoneAcc) {
    let mask = velvetpng::mask::compute_visual_mask(orig, w, h, layout);
    let bpp = layout.channels();
    let (mut det, mut trn, mut smt) = (ZoneAcc::default(), ZoneAcc::default(), ZoneAcc::default());
    for y in 0..h as usize {
        for x in 0..w as usize {
            let m = mask.at(x, y);
            let zone = if m < 0.7 {
                &mut det
            } else if m < 0.99 {
                &mut trn
            } else {
                &mut smt
            };
            zone.px += 1;
            let base = (y * w as usize + x) * bpp;
            for c in 0..bpp {
                let ae = (orig[base + c] as i32 - opt[base + c] as i32).unsigned_abs() as u8;
                zone.push(ae);
            }
        }
    }
    (det, trn, smt)
}

fn estimate_subpixel_shift(orig: &[u8], opt: &[u8], w: usize, h: usize, bpp: usize) -> (f64, f64) {
    let rb = w * bpp;
    let (mut nx, mut dx_den, mut ny, mut dy_den) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
    for y in 1..h.saturating_sub(1) {
        for x in 1..w.saturating_sub(1) {
            for c in 0..bpp {
                let i = y * rb + x * bpp + c;
                let e = opt[i] as f64 - orig[i] as f64;
                let gx = 0.5 * (orig[i + bpp] as f64 - orig[i - bpp] as f64);
                let gy = 0.5 * (orig[i + rb] as f64 - orig[i - rb] as f64);
                nx += e * gx;
                dx_den += gx * gx;
                ny += e * gy;
                dy_den += gy * gy;
            }
        }
    }
    let sx = if dx_den > 0.0 { -nx / dx_den } else { 0.0 };
    let sy = if dy_den > 0.0 { -ny / dy_den } else { 0.0 };
    (sx, sy)
}

fn make_sky_gradient_1080p() -> (Vec<u8>, u32, u32) {
    let (w, h) = (1920u32, 1080u32);
    let mut buf = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h {
        let t = y as f64 / (h - 1) as f64;
        let r = (28.0 + 185.0 * t.powf(1.35)).round().clamp(0.0, 255.0) as u8;
        let g = (62.0 + 165.0 * t.powf(1.15)).round().clamp(0.0, 255.0) as u8;
        let b = (138.0 + 112.0 * t.powf(0.85)).round().clamp(0.0, 255.0) as u8;
        for _ in 0..w {
            buf.extend_from_slice(&[r, g, b]);
        }
    }
    (buf, w, h)
}

fn make_studio_vignette_1080p() -> (Vec<u8>, u32, u32) {
    let (w, h) = (1920u32, 1080u32);
    let mut buf = Vec::with_capacity((w * h * 3) as usize);
    let cx = (w - 1) as f64 * 0.5;
    let cy = (h - 1) as f64 * 0.5;
    let max_d = (cx * cx + cy * cy).sqrt();
    for y in 0..h {
        for x in 0..w {
            let dx = x as f64 - cx;
            let dy = y as f64 - cy;
            let d = (dx * dx + dy * dy).sqrt() / max_d;
            let lum = (210.0 * (1.0 - 0.72 * d * d)).clamp(0.0, 255.0);
            buf.extend_from_slice(&[
                (lum * 1.01).round().clamp(0.0, 255.0) as u8,
                (lum * 0.99).round().clamp(0.0, 255.0) as u8,
                (lum * 0.96).round().clamp(0.0, 255.0) as u8,
            ]);
        }
    }
    (buf, w, h)
}

fn main() {
    let corpus = common::full_corpus();
    let presets = [
        ("Lossless", Preset::Lossless),
        ("Archival", Preset::Archival),
        ("Balanced", Preset::Balanced),
        ("Compact", Preset::Compact),
    ];
    let out_dir = Path::new("eval_artifacts/final_presets");

    println!(
        "{:<21} {:<8} {:>7} {:>7} {:>7} {:>7} {:>7} {:>6} {:>6} {:>4} {:>8} {:>7} {:>7} {:>7} {:>7} {:>6}",
        "Image",
        "Preset",
        "OrigB",
        "OutB",
        "Saved%",
        "Time_ms",
        "UniqC",
        "PSNR",
        "MSE",
        "MaxE",
        "Min/Max",
        "Bias",
        "MAE",
        "SSIM",
        "OkΔE_m",
        "Zero%"
    );
    println!("{}", "-".repeat(142));

    for img in &corpus {
        let orig_layout = layout_of(img.color_type);
        let base_png =
            common::encode_reference_png(&img.pixels, img.width, img.height, img.color_type);
        let mut ref_pixels = img.pixels.clone();
        clear_hidden_alpha_pixels(&mut ref_pixels, orig_layout);

        for (pname, preset) in presets {
            let mut cfg = OptimizeConfig::from_preset(preset);
            cfg.skip_if_larger = false;
            let (opt_png, report) = optimize_png_bytes(&base_png, &cfg).expect("optimize");
            let decoded = decode_png(&opt_png, &OptimizeConfig::default()).expect("decode");
            let opt_expanded = expand_to_layout(&decoded.pixels, decoded.layout, orig_layout);

            // Lossless preserves hidden RGB under alpha == 0 by default; compare against raw pixels.
            let cmp_ref = if preset == Preset::Lossless {
                &img.pixels
            } else {
                &ref_pixels
            };
            let m = compute_metrics(cmp_ref, &opt_expanded, img.width, img.height, orig_layout);
            let saved = (1.0 - (opt_png.len() as f64 / base_png.len() as f64)) * 100.0;
            let psnr_str = if m.psnr_db.is_infinite() {
                "inf".to_string()
            } else {
                format!("{:.2}", m.psnr_db)
            };
            let minmax = format!("{:+}/{:+}", m.min_signed_err, m.max_signed_err);

            println!(
                "{:<21} {:<8} {:>7} {:>7} {:>6.1}% {:>7.2} {:>7} {:>6} {:>6.2} {:>4} {:>8} {:>+7.3} {:>7.3} {:>7.4} {:>7.4} {:>5.1}%",
                img.name,
                pname,
                base_png.len(),
                opt_png.len(),
                saved,
                report.elapsed_ms,
                m.unique_colors_opt,
                psnr_str,
                m.mse,
                m.max_abs_err,
                minmax,
                m.mean_signed_bias,
                m.mae,
                m.ssim,
                m.mean_oklab_de,
                report.zero_residual_pct
            );

            // Emit 200% zoomed side-by-side crops + 16x diff maps for every lossy preset
            if orig_layout == PixelLayout::Rgb8
                && preset != Preset::Lossless
                && matches!(
                    img.name,
                    "portrait_skin_grain" | "hair_edges_bokeh" | "microtexture_pores"
                )
            {
                let stem = format!("{}_{}", img.name, pname.to_lowercase());
                common::write_visual_inspection_artifacts(
                    out_dir,
                    &stem,
                    &ref_pixels,
                    &opt_expanded,
                    img.width,
                    img.height,
                    96,
                    72,
                    96,
                    96,
                );
            }
        }
        println!();
    }

    println!("=== Zone-Split Quality (Detail: mask < 0.7, Mid: 0.7..0.99, Smooth: mask >= 0.99) ===");
    println!(
        "{:<21} {:<8} {:>6} {:>6} {:>6} {:>7} {:>6} {:>7} {:>6} {:>7} {:>6}",
        "Image", "Preset", "Det%", "Mid%", "Sm%", "DetMAE", "DetEx%", "MidMAE", "MidEx%", "SmMAE", "SmEx%"
    );
    println!("{}", "-".repeat(102));
    for img in &corpus {
        if !matches!(
            img.name,
            "portrait_skin_grain"
                | "hair_edges_bokeh"
                | "microtexture_pores"
                | "alpha_cutout_feather"
                | "grayscale_portrait"
        ) {
            continue;
        }
        let orig_layout = layout_of(img.color_type);
        let base_png =
            common::encode_reference_png(&img.pixels, img.width, img.height, img.color_type);
        let mut ref_pixels = img.pixels.clone();
        clear_hidden_alpha_pixels(&mut ref_pixels, orig_layout);
        let total_px = (img.width as usize) * (img.height as usize);
        for (pname, preset) in presets {
            if preset == Preset::Lossless {
                continue;
            }
            let mut cfg = OptimizeConfig::from_preset(preset);
            cfg.skip_if_larger = false;
            let (opt_png, _) = optimize_png_bytes(&base_png, &cfg).expect("optimize");
            let decoded = decode_png(&opt_png, &OptimizeConfig::default()).expect("decode");
            let opt_expanded = expand_to_layout(&decoded.pixels, decoded.layout, orig_layout);
            let (det, trn, smt) =
                zone_split_stats(&ref_pixels, &opt_expanded, img.width, img.height, orig_layout);
            println!(
                "{:<21} {:<8} {:>5.1}% {:>5.1}% {:>5.1}% {:>7.3} {:>5.1}% {:>7.3} {:>5.1}% {:>7.3} {:>5.1}%",
                img.name,
                pname,
                100.0 * det.px as f64 / total_px as f64,
                100.0 * trn.px as f64 / total_px as f64,
                100.0 * smt.px as f64 / total_px as f64,
                det.mae(),
                det.exact_pct(),
                trn.mae(),
                trn.exact_pct(),
                smt.mae(),
                smt.exact_pct(),
            );
        }
        println!();
    }

    println!("=== Large Smooth Gradients (1920x1080, skip_if_larger = false) ===");
    println!(
        "{:<22} {:<8} {:>9} {:>9} {:>7} {:>7} {:>6} {:>4} {:>7} {:>8} {:>4} {:>7} {:>6} {:>17}",
        "Image", "Preset", "OrigB", "OutB", "Saved%", "Time_ms", "PSNR", "MaxE", "Bias", "MaxRowB", "MaxJ", "OkΔE_m", "Zero%", "Shift(dx,dy)px"
    );
    println!("{}", "-".repeat(136));
    for (name, (pixels, w, h)) in [
        ("sky_gradient_1080p", make_sky_gradient_1080p()),
        ("studio_vignette_1080p", make_studio_vignette_1080p()),
    ] {
        let mut base_cfg = OptimizeConfig::from_preset(Preset::Lossless);
        base_cfg.skip_if_larger = false;
        let (base_png, _) =
            velvetpng::optimize_raw_pixels(&pixels, w, h, PixelLayout::Rgb8, &base_cfg)
                .expect("base lossless");
        for (pname, preset) in presets {
            let mut cfg = OptimizeConfig::from_preset(preset);
            cfg.skip_if_larger = false;
            let (opt_png, report) = optimize_png_bytes(&base_png, &cfg).expect("optimize");
            let decoded = decode_png(&opt_png, &OptimizeConfig::default()).expect("decode");
            let m = compute_metrics(&pixels, &decoded.pixels, w, h, PixelLayout::Rgb8);
            let (max_rb, max_j) =
                max_row_bias_and_jump(&pixels, &decoded.pixels, w as usize, h as usize, 3);
            let (sx, sy) =
                estimate_subpixel_shift(&pixels, &decoded.pixels, w as usize, h as usize, 3);
            let saved = (1.0 - (opt_png.len() as f64 / base_png.len() as f64)) * 100.0;
            let psnr_str = if m.psnr_db.is_infinite() {
                "inf".to_string()
            } else {
                format!("{:.2}", m.psnr_db)
            };
            println!(
                "{:<22} {:<8} {:>9} {:>9} {:>6.1}% {:>7.1} {:>6} {:>4} {:>+7.3} {:>+8.3} {:>4} {:>7.4} {:>5.1}% ({:>+6.3},{:>+6.3})",
                name, pname, base_png.len(), opt_png.len(), saved, report.elapsed_ms,
                psnr_str, m.max_abs_err, m.mean_signed_bias, max_rb, max_j,
                m.mean_oklab_de, report.zero_residual_pct, sx, sy
            );
        }
        println!();
    }
}
