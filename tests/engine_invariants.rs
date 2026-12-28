mod common;

use velvetpng::codec::{clear_hidden_alpha_pixels, encode_png_from_filtered};
use velvetpng::config::{OptimizeConfig, PixelLayout, Preset};
use velvetpng::engine::{optimize_pixels_lossy, velvet_avg};
use velvetpng::filter::{PngFilter, unfilter_row};
use velvetpng::mask::compute_visual_mask;
use velvetpng::metrics::compute_metrics;
use velvetpng::optimize_raw_pixels_with_progress;

fn unfilter_all(filtered: &[u8], width: u32, height: u32, layout: PixelLayout) -> Vec<u8> {
    let bpp = layout.channels();
    let row_bytes = width as usize * bpp;
    let mut prev = vec![0u8; row_bytes];
    let mut row_out = vec![0u8; row_bytes];
    let mut recon = Vec::with_capacity(row_bytes * height as usize);
    for y in 0..height as usize {
        let start = y * (row_bytes + 1);
        let f = PngFilter::from_u8(filtered[start]).expect("valid filter byte");
        unfilter_row(f, &filtered[start + 1..start + 1 + row_bytes], &prev, bpp, &mut row_out);
        recon.extend_from_slice(&row_out);
        prev.copy_from_slice(&row_out);
    }
    recon
}

#[test]
fn velvet_avg_preserves_alpha_zero_and_roundtrips_filtered_stream() {
    let img = common::alpha_cutout_feather(128, 128);
    let mask = compute_visual_mask(&img.pixels, img.width, img.height, PixelLayout::Rgba8);

    let mut last_done = 0u32;
    let out = optimize_pixels_lossy(
        &img.pixels,
        img.width,
        img.height,
        PixelLayout::Rgba8,
        Preset::Balanced.quality(),
        &mask,
        &mut |done, total| {
            assert!(done >= last_done && done <= total);
            last_done = done;
        },
    );
    assert_eq!(last_done, img.height);
    assert_eq!(out.filter_counts.iter().sum::<u32>(), img.height);

    let unfilt = unfilter_all(&out.filtered, img.width, img.height, PixelLayout::Rgba8);
    assert_eq!(unfilt, out.reconstructed);

    for (o, r) in img.pixels.chunks_exact(4).zip(out.reconstructed.chunks_exact(4)) {
        if o[3] == 0 {
            assert_eq!(r[3], 0, "alpha==0 corrupted");
        }
        if o[3] == 255 {
            assert_eq!(r[3], 255, "opaque alpha==255 corrupted");
        }
    }
}

#[test]
fn velvet_avg_pins_opaque_pixels_bordering_transparent_cutouts() {
    // Test both cleared hidden RGB and non-zero garbage hidden RGB beside opaque cutout pixels.
    for clear_hidden in [true, false] {
        let (w, h) = (16usize, 16usize);
        let mut pixels = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 4;
                if x < 6 || y < 5 {
                    pixels[i..i + 4].copy_from_slice(&[240, 13, 199, 0]);
                } else {
                    pixels[i..i + 4].copy_from_slice(&[197, 143, 89, 255]);
                }
            }
        }
        if clear_hidden {
            clear_hidden_alpha_pixels(&mut pixels, PixelLayout::Rgba8);
        }
        let mask = compute_visual_mask(&pixels, w as u32, h as u32, PixelLayout::Rgba8);
        let out = optimize_pixels_lossy(
            &pixels,
            w as u32,
            h as u32,
            PixelLayout::Rgba8,
            100,
            &mask,
            &mut |_, _| {},
        );
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 4;
                let a = pixels[i + 3];
                let left_zero = x > 0 && pixels[i - 1] == 0;
                let up_zero = y > 0 && pixels[i - w * 4 + 3] == 0;
                if a > 0 && (left_zero || up_zero) {
                    assert_eq!(
                        &out.reconstructed[i..i + 3],
                        &pixels[i..i + 3],
                        "boundary RGB corrupted at ({x},{y}) clear_hidden={clear_hidden}"
                    );
                }
            }
        }
    }
}

#[test]
fn velvet_avg_handles_gray_alpha_multi_row_and_degenerate_dimensions() {
    // Explicit multi-row GrayAlpha8 test exercising Average filter on both channels.
    let (gw, gh) = (32u32, 16u32);
    let mut ga = Vec::with_capacity((gw * gh * 2) as usize);
    for y in 0..gh {
        for x in 0..gw {
            let l = ((x * 7 + y * 5) % 256) as u8;
            let a = if x < 8 {
                0
            } else if x < 16 {
                ((x - 8) * 32) as u8
            } else {
                255
            };
            ga.extend_from_slice(&[l, a]);
        }
    }
    let ga_mask = compute_visual_mask(&ga, gw, gh, PixelLayout::GrayAlpha8);
    let ga_out = optimize_pixels_lossy(&ga, gw, gh, PixelLayout::GrayAlpha8, 80, &ga_mask, &mut |_, _| {});
    assert_eq!(unfilter_all(&ga_out.filtered, gw, gh, PixelLayout::GrayAlpha8), ga_out.reconstructed);
    assert_eq!(ga_out.filter_counts[PngFilter::Average.as_usize()], gh - 1);

    for img in [
        common::edge_1x1(),
        common::edge_1x64(),
        common::edge_64x1(),
        common::edge_17x13(),
    ] {
        let layout = match img.color_type {
            png::ColorType::Grayscale => PixelLayout::Gray8,
            png::ColorType::GrayscaleAlpha => PixelLayout::GrayAlpha8,
            png::ColorType::Rgb => PixelLayout::Rgb8,
            png::ColorType::Rgba => PixelLayout::Rgba8,
            _ => unreachable!(),
        };
        let mask = compute_visual_mask(&img.pixels, img.width, img.height, layout);
        let out = optimize_pixels_lossy(
            &img.pixels,
            img.width,
            img.height,
            layout,
            Preset::Balanced.quality(),
            &mask,
            &mut |_, _| {},
        );
        let unfilt = unfilter_all(&out.filtered, img.width, img.height, layout);
        assert_eq!(unfilt, out.reconstructed, "failed {}", img.name);
        if img.width == 1 {
            assert_eq!(out.reconstructed, img.pixels, "width==1 must be lossless");
        }
    }

    // `edge_1x64` must not balloon under Average with virtual a=0.
    let e1 = common::edge_1x64();
    let e1_layout = match e1.color_type {
        png::ColorType::Grayscale => PixelLayout::Gray8,
        png::ColorType::GrayscaleAlpha => PixelLayout::GrayAlpha8,
        png::ColorType::Rgb => PixelLayout::Rgb8,
        png::ColorType::Rgba => PixelLayout::Rgba8,
        _ => unreachable!(),
    };
    let e1_mask = compute_visual_mask(&e1.pixels, e1.width, e1.height, e1_layout);
    let base = common::encode_reference_png(&e1.pixels, e1.width, e1.height, e1.color_type);
    let out1 = optimize_pixels_lossy(&e1.pixels, e1.width, e1.height, e1_layout, 80, &e1_mask, &mut |_, _| {});
    let enc1 = encode_png_from_filtered(e1.width, e1.height, e1_layout, &out1.filtered, &[], &[], 6).unwrap();
    assert!(enc1.len() <= base.len() + 8, "edge_1x64 bloated: {} vs {}", enc1.len(), base.len());
}

#[test]
fn velvet_avg_keep_recon_false_matches_true_and_quality_sweep_is_smooth() {
    let img = common::portrait_skin_grain(64, 64);
    let mask = compute_visual_mask(&img.pixels, img.width, img.height, PixelLayout::Rgb8);

    // Public raw-pixel path (keep_recon = false) must match full-recon velvet_avg + encode.
    for q in [0u8, 1, 25, 50, 64, 65, 80, 100] {
        let full = velvet_avg::optimize(&img.pixels, 64, 64, PixelLayout::Rgb8, q, &mask, &mut |_, _| {});
        let full_png = encode_png_from_filtered(64, 64, PixelLayout::Rgb8, &full.filtered, &[], &[], 6).unwrap();
        let cfg = OptimizeConfig::with_quality(q);
        let (slim_png, rep) = optimize_raw_pixels_with_progress(
            &img.pixels,
            64,
            64,
            PixelLayout::Rgb8,
            &cfg,
            |_, _| {},
        )
        .unwrap();
        assert_eq!(slim_png, full_png, "keep_recon=false PNG mismatch at q={q}");
        assert_eq!(rep.filter_counts, full.filter_counts);
    }

    // Continuous parameter interpolation across q=64 -> q=65: no abrupt parameter step.
    let p64 = velvet_avg::VelvetAvgParams::from_quality(64);
    let p65 = velvet_avg::VelvetAvgParams::from_quality(65);
    assert!((p65.q_smooth - p64.q_smooth).abs() < 0.04);
    assert!((p65.q_edge - p64.q_edge).abs() < 0.01);
    assert!((p65.dz_smooth - p64.dz_smooth).abs() < 0.05);
    let o64 = velvet_avg::optimize(&img.pixels, 64, 64, PixelLayout::Rgb8, 64, &mask, &mut |_, _| {});
    let o65 = velvet_avg::optimize(&img.pixels, 64, 64, PixelLayout::Rgb8, 65, &mask, &mut |_, _| {});
    let m64 = compute_metrics(&img.pixels, &o64.reconstructed, 64, 64, PixelLayout::Rgb8);
    let m65 = compute_metrics(&img.pixels, &o65.reconstructed, 64, 64, PixelLayout::Rgb8);
    assert!(
        (m64.psnr_db - m65.psnr_db).abs() < 0.35,
        "PSNR jumped across q=64->65: {:.2} vs {:.2}",
        m64.psnr_db,
        m65.psnr_db
    );
    assert!(m64.max_abs_err <= 3 && m65.max_abs_err <= 3);

    // Full monotonicity of dither_amp across 1..=100.
    let mut prev_d = 0.0f32;
    for q in 1..=100u8 {
        let p = velvet_avg::VelvetAvgParams::from_quality(q);
        assert!(p.dither_amp >= prev_d - f32::EPSILON, "non-monotonic dither_amp at q={q}");
        prev_d = p.dither_amp;
    }
}

#[test]
fn velvet_avg_meets_isotropic_quality_and_solid_color_invariants() {
    let solid = common::solid_color(64, 64);
    let solid_mask = compute_visual_mask(&solid.pixels, solid.width, solid.height, PixelLayout::Rgb8);
    for preset in [Preset::Archival, Preset::Balanced, Preset::Compact] {
        let out = optimize_pixels_lossy(
            &solid.pixels,
            solid.width,
            solid.height,
            PixelLayout::Rgb8,
            preset.quality(),
            &solid_mask,
            &mut |_, _| {},
        );
        assert_eq!(out.reconstructed, solid.pixels, "solid_color drifted on {preset:?}");
    }

    let img = common::portrait_skin_grain(256, 256);
    let mask = compute_visual_mask(&img.pixels, img.width, img.height, PixelLayout::Rgb8);
    for (preset, min_psnr, max_err) in [
        (Preset::Archival, 49.0, 2u8),
        (Preset::Balanced, 45.5, 2u8),
        (Preset::Compact, 43.5, 3u8),
    ] {
        let out = optimize_pixels_lossy(
            &img.pixels,
            img.width,
            img.height,
            PixelLayout::Rgb8,
            preset.quality(),
            &mask,
            &mut |_, _| {},
        );
        let m = compute_metrics(&img.pixels, &out.reconstructed, 256, 256, PixelLayout::Rgb8);
        assert!(m.max_abs_err <= max_err, "{preset:?} max_abs_err={}", m.max_abs_err);
        assert!(m.psnr_db >= min_psnr, "{preset:?} PSNR={:.2}", m.psnr_db);
        assert_eq!(out.filter_counts[PngFilter::Sub.as_usize()], 1);
        assert_eq!(out.filter_counts[PngFilter::Average.as_usize()], img.height - 1);
        assert_eq!(out.filter_counts[PngFilter::Paeth.as_usize()], 0);
    }
}

#[test]
fn velvet_avg_bypasses_1d_constant_and_repeated_rows_losslessly() {
    // Alternating bands of horizontally constant rows and repeated rows (Rgb8).
    let (w, h) = (64u32, 32u32);
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h {
        let row_y = y / 2; // every odd row duplicates the preceding row -> Up bypass
        let r = (30 + row_y * 7) as u8;
        let g = (60 + row_y * 5) as u8;
        let b = (120 + row_y * 3) as u8;
        for _ in 0..w {
            rgb.extend_from_slice(&[r, g, b]);
        }
    }
    let mask = compute_visual_mask(&rgb, w, h, PixelLayout::Rgb8);
    let out = optimize_pixels_lossy(&rgb, w, h, PixelLayout::Rgb8, Preset::Compact.quality(), &mask, &mut |_, _| {});
    let mut cfg_cmp = velvetpng::OptimizeConfig::from_preset(Preset::Compact);
    cfg_cmp.skip_if_larger = false;
    cfg_cmp.compression_level = 6;
    cfg_cmp.clear_hidden_alpha = false;
    let out_png = encode_png_from_filtered(w, h, PixelLayout::Rgb8, &out.filtered, &[], &[], 6).unwrap();
    let (slim_png, slim_rep) = velvetpng::optimize_raw_pixels_with_progress(
        &rgb,
        w,
        h,
        PixelLayout::Rgb8,
        &cfg_cmp,
        |_, _| {},
    )
    .unwrap();
    assert_eq!(out.reconstructed, rgb, "1D constant/repeated rows must remain bit-exact");
    assert_eq!(unfilter_all(&out.filtered, w, h, PixelLayout::Rgb8), out.reconstructed);
    assert_eq!(slim_png, out_png, "keep_recon=false must match true on bypass rows");
    assert_eq!(slim_rep.filter_counts, out.filter_counts);
    assert!(out.filter_counts[PngFilter::Up.as_usize()] > 0);
    assert!(out.filter_counts[PngFilter::Paeth.as_usize()] > 0);

    // Varying row followed immediately by horizontally constant row must fall back to `Sub`
    // (NOT `Paeth`), and preserve bit-exact reconstruction across layouts and `keep_recon = false`.
    for (layout, alpha_hidden) in [
        (PixelLayout::Gray8, false),
        (PixelLayout::GrayAlpha8, false),
        (PixelLayout::Rgb8, false),
        (PixelLayout::Rgba8, false),
        (PixelLayout::Rgba8, true),
    ] {
        let bpp = layout.channels();
        let (tw, th) = (16u32, 6u32);
        let mut buf = vec![0u8; (tw * th) as usize * bpp];
        for y in 0..th as usize {
            for x in 0..tw as usize {
                let i = (y * tw as usize + x) * bpp;
                match y {
                    // Normal -> constant (below varying row => Sub!) -> repeated (Up!) -> constant (Paeth!) -> normal -> constant (Sub!)
                    0 | 4 => {
                        for c in 0..bpp {
                            buf[i + c] = if layout.has_alpha() && c == bpp - 1 {
                                255
                            } else {
                                ((x * 17 + y * 31 + c * 43) % 256) as u8
                            };
                        }
                    }
                    1 | 2 => {
                        for c in 0..bpp {
                            buf[i + c] = if layout.has_alpha() && c == bpp - 1 {
                                if alpha_hidden { 0 } else { 200 }
                            } else if alpha_hidden {
                                (100 + c * 23) as u8
                            } else {
                                (40 + c * 11) as u8
                            };
                        }
                    }
                    3 => {
                        for c in 0..bpp {
                            buf[i + c] = if layout.has_alpha() && c == bpp - 1 {
                                255
                            } else {
                                (80 + c * 19) as u8
                            };
                        }
                    }
                    _ => {
                        for c in 0..bpp {
                            buf[i + c] = if layout.has_alpha() && c == bpp - 1 {
                                0
                            } else {
                                12
                            };
                        }
                    }
                }
            }
        }
        let m = compute_visual_mask(&buf, tw, th, layout);
        let r_true = optimize_pixels_lossy(
            &buf, tw, th, layout, Preset::Compact.quality(), &m, &mut |_, _| {},
        );
        let r_true_png =
            encode_png_from_filtered(tw, th, layout, &r_true.filtered, &[], &[], 6).unwrap();
        let (r_false_png, r_false_rep) = velvetpng::optimize_raw_pixels_with_progress(
            &buf, tw, th, layout, &cfg_cmp, |_, _| {},
        )
        .unwrap();
        let dec = unfilter_all(&r_true.filtered, tw, th, layout);
        assert_eq!(dec, r_true.reconstructed, "{layout:?} unfilter mismatch");
        assert_eq!(r_true_png, r_false_png, "{layout:?} (hidden={alpha_hidden}) keep_recon mismatch");
        assert_eq!(r_true.filter_counts, r_false_rep.filter_counts);
        // Also verify `clear_hidden_alpha = true` round-trips strictly cleanly on hidden RGB.
        if alpha_hidden {
            let mut cfg_clr = cfg_cmp.clone();
            cfg_clr.clear_hidden_alpha = true;
            let (clr_png, _) = velvetpng::optimize_raw_pixels_with_progress(
                &buf, tw, th, layout, &cfg_clr, |_, _| {},
            )
            .unwrap();
            let dec_clr = velvetpng::codec::decode_png(&clr_png, &cfg_clr).unwrap();
            let mut expected = buf.clone();
            velvetpng::codec::clear_hidden_alpha_pixels(&mut expected, layout);
            let rb = tw as usize * bpp;
            for by in [1usize, 2, 3, 5] {
                assert_eq!(
                    &dec_clr.pixels[by * rb..(by + 1) * rb],
                    &expected[by * rb..(by + 1) * rb],
                    "clear_hidden_alpha bypass row {by} corrupted"
                );
            }
        }
        // Verify all bypass rows (y = 1, 2, 3, 5) are strictly bit-exact (including hidden RGB).
        let rb = tw as usize * bpp;
        for by in [1usize, 2, 3, 5] {
            assert_eq!(
                &dec[by * rb..(by + 1) * rb],
                &buf[by * rb..(by + 1) * rb],
                "{layout:?} (hidden={alpha_hidden}) bypass row {by} corrupted"
            );
        }
        assert!(r_true.filter_counts[PngFilter::Sub.as_usize()] >= 2, "{layout:?} expected Sub fallback");
        assert!(r_true.filter_counts[PngFilter::Up.as_usize()] >= 1, "{layout:?} expected Up bypass");
        assert!(r_true.filter_counts[PngFilter::Paeth.as_usize()] >= 1, "{layout:?} expected Paeth bypass");
    }

    // Width == 2 (minimum width entering bypass) and height == 1 (bypass skipped).
    let w2 = vec![10u8, 20, 30, 10, 20, 30, 10, 20, 30, 10, 20, 30, 11, 21, 31, 11, 21, 31];
    let m2 = compute_visual_mask(&w2, 2, 3, PixelLayout::Rgb8);
    let r2 = optimize_pixels_lossy(&w2, 2, 3, PixelLayout::Rgb8, Preset::Compact.quality(), &m2, &mut |_, _| {});
    assert_eq!(r2.reconstructed, w2);
    assert_eq!(unfilter_all(&r2.filtered, 2, 3, PixelLayout::Rgb8), w2);

    let h1 = vec![50u8, 60, 70, 50, 60, 70, 50, 60, 70];
    let m1 = compute_visual_mask(&h1, 3, 1, PixelLayout::Rgb8);
    let r1 = optimize_pixels_lossy(&h1, 3, 1, PixelLayout::Rgb8, Preset::Compact.quality(), &m1, &mut |_, _| {});
    assert_eq!(r1.reconstructed, h1);
    assert_eq!(unfilter_all(&r1.filtered, 3, 1, PixelLayout::Rgb8), h1);
    assert_eq!(r1.filter_counts[PngFilter::Up.as_usize()], 0);
    assert_eq!(r1.filter_counts[PngFilter::Paeth.as_usize()], 0);
}

#[test]
fn velvet_avg_quality_bounds_and_transitions_across_1_to_100() {
    let img = common::portrait_skin_grain(128, 128);
    let mask = compute_visual_mask(&img.pixels, 128, 128, PixelLayout::Rgb8);
    for q in 1u8..=100 {
        let p = velvetpng::engine::velvet_avg::VelvetAvgParams::from_quality(q);
        let expected_cap = (p.max_err - 1e-4).ceil().max(1.0) as i32;
        if q == 1 || q == 25 || q == 50 {
            assert_eq!(expected_cap, 2, "q={q}");
        } else if q == 80 {
            assert_eq!(expected_cap, 3, "q={q}");
        } else if q == 100 {
            assert_eq!(expected_cap, 4, "q={q}");
        }
        let out = optimize_pixels_lossy(&img.pixels, 128, 128, PixelLayout::Rgb8, q, &mask, &mut |_, _| {});
        let max_err = img
            .pixels
            .iter()
            .zip(&out.reconstructed)
            .map(|(&a, &b)| (a as i32 - b as i32).abs())
            .max()
            .unwrap_or(0);
        assert!(
            max_err <= expected_cap,
            "q={q}: max_err {max_err} exceeded cap {expected_cap}"
        );
    }
    // Check monotonicity of `sd_gain` across all q = 1..=100.
    for q in 1u8..100 {
        let p0 = velvetpng::engine::velvet_avg::VelvetAvgParams::from_quality(q);
        let p1 = velvetpng::engine::velvet_avg::VelvetAvgParams::from_quality(q + 1);
        assert!(p1.sd_gain + 1e-6 >= p0.sd_gain, "sd_gain non-monotonic at {q}->{}", q + 1);
        assert!(p1.sd_gain / (1.0 - 0.75) <= 1.0 + 1e-5, "DC gain > 1.0 at q={}", q + 1);
    }
}

#[test]
fn velvet_avg_suppresses_smooth_vignette_shift_and_avoids_compact_inversion() {
    let (w, h) = (512u32, 512u32);
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    let cx = (w - 1) as f64 * 0.5;
    let cy = (h - 1) as f64 * 0.5;
    let max_d = (cx * cx + cy * cy).sqrt();
    for y in 0..h {
        for x in 0..w {
            let d = ((x as f64 - cx).powi(2) + (y as f64 - cy).powi(2)).sqrt() / max_d;
            let lum = (210.0 * (1.0 - 0.72 * d * d)).clamp(0.0, 255.0);
            rgb.extend_from_slice(&[
                (lum * 1.01).round().clamp(0.0, 255.0) as u8,
                (lum * 0.99).round().clamp(0.0, 255.0) as u8,
                (lum * 0.96).round().clamp(0.0, 255.0) as u8,
            ]);
        }
    }
    let mask = compute_visual_mask(&rgb, w, h, PixelLayout::Rgb8);
    let bal = optimize_pixels_lossy(&rgb, w, h, PixelLayout::Rgb8, Preset::Balanced.quality(), &mask, &mut |_, _| {});
    let cmp = optimize_pixels_lossy(&rgb, w, h, PixelLayout::Rgb8, Preset::Compact.quality(), &mask, &mut |_, _| {});

    let bal_png = encode_png_from_filtered(w, h, PixelLayout::Rgb8, &bal.filtered, &[], &[], 6).unwrap();
    let cmp_png = encode_png_from_filtered(w, h, PixelLayout::Rgb8, &cmp.filtered, &[], &[], 6).unwrap();
    assert!(
        cmp_png.len() < bal_png.len(),
        "Compact ({} B) must be smaller than Balanced ({} B) on smooth vignette",
        cmp_png.len(),
        bal_png.len()
    );

    let shift_of = |rec: &[u8]| -> (f64, f64) {
        let rb = (w as usize) * 3;
        let (mut nx, mut dx_den, mut ny, mut dy_den) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
        for y in 1..(h as usize - 1) {
            for x in 1..(w as usize - 1) {
                for c in 0..3 {
                    let i = y * rb + x * 3 + c;
                    let e = rec[i] as f64 - rgb[i] as f64;
                    let gx = 0.5 * (rgb[i + 3] as f64 - rgb[i - 3] as f64);
                    let gy = 0.5 * (rgb[i + rb] as f64 - rgb[i - rb] as f64);
                    nx += e * gx;
                    dx_den += gx * gx;
                    ny += e * gy;
                    dy_den += gy * gy;
                }
            }
        }
        (-nx / dx_den, -ny / dy_den)
    };
    let (bsx, bsy) = shift_of(&bal.reconstructed);
    let (csx, csy) = shift_of(&cmp.reconstructed);
    assert!(
        bsx.abs() < 0.35 && bsy.abs() < 0.35,
        "Balanced subpixel shift too large on vignette: ({bsx:+.3}, {bsy:+.3}) px"
    );
    assert!(
        csx.abs() < 0.55 && csy.abs() < 0.55,
        "Compact subpixel shift too large on vignette: ({csx:+.3}, {csy:+.3}) px"
    );

    // Also verify Compact is meaningfully smaller than Balanced on portrait_skin_grain.
    let port = common::portrait_skin_grain(256, 256);
    let pmask = compute_visual_mask(&port.pixels, 256, 256, PixelLayout::Rgb8);
    let pbal = optimize_pixels_lossy(&port.pixels, 256, 256, PixelLayout::Rgb8, Preset::Balanced.quality(), &pmask, &mut |_, _| {});
    let pcmp = optimize_pixels_lossy(&port.pixels, 256, 256, PixelLayout::Rgb8, Preset::Compact.quality(), &pmask, &mut |_, _| {});
    let pbal_png = encode_png_from_filtered(256, 256, PixelLayout::Rgb8, &pbal.filtered, &[], &[], 6).unwrap();
    let pcmp_png = encode_png_from_filtered(256, 256, PixelLayout::Rgb8, &pcmp.filtered, &[], &[], 6).unwrap();
    assert!(
        (pcmp_png.len() as f64) <= (pbal_png.len() as f64) * 0.85,
        "Compact ({} B) should be meaningfully smaller than Balanced ({} B) on portrait",
        pcmp_png.len(),
        pbal_png.len()
    );
}

#[test]
fn velvet_avg_chroma_coupling_keeps_neutral_gradient_neutral_and_alpha_independent() {
    // Non-gray near-neutral Rgba8 ramp: avoids `-> GrayAlpha8` compaction so `slim_png` exercises
    // `shared_rgb_r`, and creates real 1-LSB inter-channel residual differences (`spread <= 1.25`).
    let (w, h) = (128u32, 128u32);
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    let mut rgba_alt_rgb = Vec::with_capacity((w * h * 4) as usize);
    let mut rgba_chromatic = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let base = (40.0 + 160.0 * ((x + y) as f64 / (w + h - 2) as f64)).round() as u8;
            let r = base.saturating_add(if (x + y) % 3 == 0 { 1 } else { 0 });
            let g = base;
            let b = base.saturating_sub(if y % 4 == 0 { 1 } else { 0 });
            let a = (180.0 + 55.0 * (x as f64 / (w - 1) as f64) + 12.0 * (y as f64 * 0.08).sin())
                .round()
                .clamp(0.0, 255.0) as u8;
            rgba.extend_from_slice(&[r, g, b, a]);
            // Spatially varying RGB slopes with identical alpha: defeats shift-invariance of PNG
            // `Average` so any RGB->alpha leakage from `shared_rgb_r` changes alpha output.
            let alt_r = 240u8.saturating_sub(r);
            let alt_g = (40.0 + 160.0 * (y as f64 / (h - 1) as f64)).round() as u8;
            let alt_b = (60.0 + 140.0 * (x as f64 / (w - 1) as f64)).round() as u8;
            rgba_alt_rgb.extend_from_slice(&[alt_r, alt_g, alt_b, a]);
            // Opposite-slope RGB residuals (`spread > couple_spread = 1.25`) to test uncoupled path.
            let cr = ((x as f64 * 2.1 + y as f64 * 0.5) % 200.0 + 28.0).round() as u8;
            let cg = 128u8;
            let cb = (228.0 - ((x as f64 * 1.9 + y as f64 * 0.7) % 200.0)).round() as u8;
            rgba_chromatic.extend_from_slice(&[cr, cg, cb, a]);
        }
    }
    let mask = compute_visual_mask(&rgba, w, h, PixelLayout::Rgba8);
    let bal = optimize_pixels_lossy(
        &rgba,
        w,
        h,
        PixelLayout::Rgba8,
        Preset::Balanced.quality(),
        &mask,
        &mut |_, _| {},
    );
    let bal_alt = optimize_pixels_lossy(
        &rgba_alt_rgb,
        w,
        h,
        PixelLayout::Rgba8,
        Preset::Balanced.quality(),
        &mask,
        &mut |_, _| {},
    );
    let arch = optimize_pixels_lossy(
        &rgba,
        w,
        h,
        PixelLayout::Rgba8,
        Preset::Archival.quality(),
        &mask,
        &mut |_, _| {},
    );
    let low_mask = velvetpng::mask::VisualMask {
        width: w,
        height: h,
        tolerance_scale: vec![0.69; (w * h) as usize],
    };
    let bal_low_mask = optimize_pixels_lossy(
        &rgba,
        w,
        h,
        PixelLayout::Rgba8,
        Preset::Balanced.quality(),
        &low_mask,
        &mut |_, _| {},
    );
    let full_mask = velvetpng::mask::VisualMask {
        width: w,
        height: h,
        tolerance_scale: vec![1.0; (w * h) as usize],
    };
    let bal_chromatic = optimize_pixels_lossy(
        &rgba_chromatic,
        w,
        h,
        PixelLayout::Rgba8,
        Preset::Balanced.quality(),
        &full_mask,
        &mut |_, _| {},
    );

    let mut cfg = velvetpng::OptimizeConfig::from_preset(Preset::Balanced);
    cfg.skip_if_larger = false;
    cfg.compression_level = 6;
    cfg.clear_hidden_alpha = false;
    let full_png =
        encode_png_from_filtered(w, h, PixelLayout::Rgba8, &bal.filtered, &[], &[], 6).unwrap();
    let (slim_png, rep) = velvetpng::optimize_raw_pixels_with_progress(
        &rgba,
        w,
        h,
        PixelLayout::Rgba8,
        &cfg,
        |_, _| {},
    )
    .unwrap();
    assert_eq!(rep.output_layout, PixelLayout::Rgba8);
    assert_eq!(full_png, slim_png, "keep_recon=false must match true under chroma coupling");
    assert_eq!(rep.filter_counts, bal.filter_counts);

    let stride = w as usize * 4 + 1;
    let mut identical_rgb_step_count = 0usize;
    let mut nz_total = 0usize;
    let mut nz_identical = 0usize;
    let mut arch_nz_total = 0usize;
    let mut arch_nz_identical = 0usize;
    let mut low_mask_nz_total = 0usize;
    let mut low_mask_nz_identical = 0usize;
    let mut chrom_nz_total = 0usize;
    let mut chrom_nz_identical = 0usize;
    let mut rgb_diff_count = 0usize;
    let mut coupled_zone_pixels = 0usize;
    for y in 1..h as usize {
        for x in 1..w as usize {
            let i = (y * w as usize + x) * 4;
            let off = y * stride + 1 + x * 4;
            let (dr, dg, db) = (bal.filtered[off], bal.filtered[off + 1], bal.filtered[off + 2]);
            let (adr, adg, adb) = (
                bal_alt.filtered[off],
                bal_alt.filtered[off + 1],
                bal_alt.filtered[off + 2],
            );
            if dr != adr || dg != adg || db != adb {
                rgb_diff_count += 1;
            }
            let luma = 0.299 * rgba[i] as f32
                + 0.587 * rgba[i + 1] as f32
                + 0.114 * rgba[i + 2] as f32;
            if mask.at(x, y) >= 0.95 && luma >= 90.0 {
                coupled_zone_pixels += 1;
                if dr == dg && dg == db {
                    identical_rgb_step_count += 1;
                }
                if dr != 0 || dg != 0 || db != 0 {
                    nz_total += 1;
                    if dr == dg && dg == db {
                        nz_identical += 1;
                    }
                }
                let (ar, ag, ab) =
                    (arch.filtered[off], arch.filtered[off + 1], arch.filtered[off + 2]);
                if ar != 0 || ag != 0 || ab != 0 {
                    arch_nz_total += 1;
                    if ar == ag && ag == ab {
                        arch_nz_identical += 1;
                    }
                }
                let (lr, lg, lb) = (
                    bal_low_mask.filtered[off],
                    bal_low_mask.filtered[off + 1],
                    bal_low_mask.filtered[off + 2],
                );
                if lr != 0 || lg != 0 || lb != 0 {
                    low_mask_nz_total += 1;
                    if lr == lg && lg == lb {
                        low_mask_nz_identical += 1;
                    }
                }
            }
            let (cr, cg, cb) = (
                bal_chromatic.filtered[off],
                bal_chromatic.filtered[off + 1],
                bal_chromatic.filtered[off + 2],
            );
            if (cr != 0 || cg != 0 || cb != 0) && x > 4 && y > 4 {
                chrom_nz_total += 1;
                if cr == cg && cg == cb {
                    chrom_nz_identical += 1;
                }
            }
            assert_eq!(
                bal.reconstructed[i + 3],
                bal_alt.reconstructed[i + 3],
                "alpha channel must stay independent of RGB coupling at ({x},{y})"
            );
        }
    }
    assert!(
        rgb_diff_count > 5_000,
        "rgba_alt_rgb must produce distinct RGB residuals, got {rgb_diff_count}"
    );
    assert!(coupled_zone_pixels > 1000, "expected substantial smooth/transition zone");
    assert!(
        identical_rgb_step_count as f64 / coupled_zone_pixels as f64 > 0.75,
        "expected most coupled-zone pixels to share one quantized residual, got {identical_rgb_step_count}/{coupled_zone_pixels}"
    );
    assert!(
        nz_total > 1000 && nz_identical as f64 / nz_total as f64 > 0.75,
        "expected most non-zero coupled-zone residuals to match across RGB, got {nz_identical}/{nz_total}"
    );
    assert!(
        arch_nz_total > 500 && (arch_nz_identical as f64 / arch_nz_total as f64) < 0.30,
        "Archival (couple_spread=0.0) must not couple non-zero residuals, got {arch_nz_identical}/{arch_nz_total}"
    );
    assert!(
        low_mask_nz_total > 1000
            && (low_mask_nz_identical as f64 / low_mask_nz_total as f64) < 0.30,
        "m=0.69 (< 0.70 gate) must not couple non-zero residuals, got {low_mask_nz_identical}/{low_mask_nz_total}"
    );
    assert!(
        chrom_nz_total > 1000 && (chrom_nz_identical as f64 / chrom_nz_total as f64) < 0.25,
        "opposite-slope chromatic residuals must stay uncoupled, got {chrom_nz_identical}/{chrom_nz_total}"
    );
}

#[test]
fn velvet_avg_shadow_gate_and_phase_shifted_ign_avoid_white_dot_coupling() {
    // 1. Neutral dark smooth ramp (R == G == B, Y ~ 15..40): tests BOTH `luma <= 50` gate
    //    AND genuine 120°-phase-separated IGN decorrelation (monochrome IGN fails this test!).
    let (w, h) = (128u32, 128u32);
    let mut dark_neutral = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h {
        for x in 0..w {
            let base = (15.0 + 25.0 * ((x + y) as f64 / (w + h - 2) as f64)).round() as u8;
            dark_neutral.extend_from_slice(&[base, base, base]);
        }
    }
    let mask = velvetpng::mask::VisualMask {
        width: w,
        height: h,
        tolerance_scale: vec![1.0; (w * h) as usize],
    };
    let cmp = optimize_pixels_lossy(
        &dark_neutral,
        w,
        h,
        PixelLayout::Rgb8,
        Preset::Compact.quality(),
        &mask,
        &mut |_, _| {},
    );
    let stride = w as usize * 3 + 1;
    let mut nz_total = 0usize;
    let mut nz_eq = 0usize;
    for y in 1..h as usize {
        for x in 1..w as usize {
            let off = y * stride + 1 + x * 3;
            let (r0, r1, r2) = (cmp.filtered[off], cmp.filtered[off + 1], cmp.filtered[off + 2]);
            if r0 != 0 || r1 != 0 || r2 != 0 {
                nz_total += 1;
                if r0 == r1 && r1 == r2 {
                    nz_eq += 1;
                }
            }
        }
    }
    assert!(
        nz_total > 500 && (nz_eq as f64 / nz_total as f64) < 0.30,
        "neutral deep shadow must remain uncoupled with decorrelated RGB residuals, got {nz_eq}/{nz_total}"
    );

    // 2. Dark-vs-bright RGB alpha-independence under identical VisualMask: uses `[0,0,0]`
    //    (`weber = 0.60`, `shadow_fade = 0.0`) vs `[200,200,200]` (`1.0`, `1.0`) with alpha steps
    //    that hit `|a - pred| == 3` and `>= 5` so both `weber_only` (`aq 1.80 vs 2.00`) and
    //    `fade_only` (`n = 0 vs ±0.125`) leaks change alpha pixels.
    let mut dark_rgba = Vec::with_capacity((w * h * 4) as usize);
    let mut bright_rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let phase = (x * 5 + y * 3) % 40;
            let tri = if phase < 20 { phase } else { 40 - phase };
            let a = (60 + tri * 7).clamp(1, 254) as u8;
            dark_rgba.extend_from_slice(&[0, 0, 0, a]);
            bright_rgba.extend_from_slice(&[200, 200, 200, a]);
        }
    }
    let out_dark = optimize_pixels_lossy(
        &dark_rgba,
        w,
        h,
        PixelLayout::Rgba8,
        Preset::Archival.quality(),
        &mask,
        &mut |_, _| {},
    );
    let out_bright = optimize_pixels_lossy(
        &bright_rgba,
        w,
        h,
        PixelLayout::Rgba8,
        Preset::Archival.quality(),
        &mask,
        &mut |_, _| {},
    );
    let mut large_alpha_residuals = 0usize;
    for y in 1..h as usize {
        for x in 1..w as usize {
            let off = y * (w as usize * 4 + 1) + 1 + x * 4 + 3;
            let ra = out_dark.filtered[off] as i8;
            if ra.unsigned_abs() >= 5 {
                large_alpha_residuals += 1;
            }
            let i = (y * w as usize + x) * 4 + 3;
            assert_eq!(
                out_dark.reconstructed[i], out_bright.reconstructed[i],
                "RGB luma leaked into alpha at ({x},{y})"
            );
        }
    }
    assert!(
        large_alpha_residuals > 1000,
        "alpha pattern must exercise |r| >= 5 to catch Weber scaling leaks, got {large_alpha_residuals}"
    );
}

#[test]
fn stage_progress_reports_filter_and_deflate_completion() {
    let (w, h) = (192u32, 160u32);
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h {
        for x in 0..w {
            rgb.push(((x * 3 + y) % 256) as u8);
            rgb.push(((y * 5 + x) % 256) as u8);
            rgb.push(((x ^ y) * 3 % 256) as u8);
        }
    }
    let cfg = OptimizeConfig::from_preset(Preset::Compact);
    let check_staged = |with_meta: bool| {
        let mut saw_deflate = false;
        let mut saw_intermediate_deflate = false;
        let mut last_filter_done = 0usize;
        let mut last_deflate_done = 0usize;
        let mut filter_last = None;
        let mut deflate_last = None;
        let mut deflate_calls = 0usize;
        let cb = |stage, done, total| {
            assert!(done <= total, "progress done ({done}) exceeded total ({total})");
            match stage {
                velvetpng::ProgressStage::Filter => {
                    assert!(!saw_deflate, "Filter callback fired after Deflate began");
                    assert!(done >= last_filter_done, "Filter progress regressed");
                    last_filter_done = done;
                    filter_last = Some((done, total));
                }
                velvetpng::ProgressStage::Deflate => {
                    saw_deflate = true;
                    assert!(done >= last_deflate_done, "Deflate progress regressed");
                    if done < total {
                        saw_intermediate_deflate = true;
                    }
                    last_deflate_done = done;
                    deflate_calls += 1;
                    deflate_last = Some((done, total));
                }
            }
        };
        if with_meta {
            let meta = velvetpng::PreservedChunks::default();
            velvetpng::optimize_raw_pixels_with_metadata_and_stage_progress(
                &rgb,
                w,
                h,
                PixelLayout::Rgb8,
                &cfg,
                &meta,
                cb,
            )
            .unwrap();
        } else {
            velvetpng::optimize_raw_pixels_with_stage_progress(
                &rgb,
                w,
                h,
                PixelLayout::Rgb8,
                &cfg,
                cb,
            )
            .unwrap();
        }
        assert_eq!(filter_last, Some((h as usize, h as usize)));
        assert!(deflate_calls >= 2, "expected chunked DEFLATE progress callbacks, got {deflate_calls}");
        assert!(saw_intermediate_deflate, "expected at least one intermediate Deflate callback with done < total");
        let (dd, dt) = deflate_last.expect("Deflate progress must fire");
        assert_eq!(dd, dt);
        assert!(dt > 0);
    };
    check_staged(false);
    check_staged(true);
}
