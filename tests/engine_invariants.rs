mod common;

use velvetpng::codec::{clear_hidden_alpha_pixels, encode_png_from_filtered};
use velvetpng::config::{OptimizeConfig, PixelLayout, Preset};
use velvetpng::engine::{optimize_pixels_lossy, velvet_lattice};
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
fn velvet_lattice_preserves_alpha_zero_and_roundtrips_filtered_stream() {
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
fn velvet_lattice_pins_non_transparent_pixels_bordering_transparent_cutouts() {
    // Interior 2x2 transparent cutout (`x in 4..=5 && y in 4..=5`) inside a 24x16 linear RGB
    // plane so NO row triggers 1D lossless bypass and pure `left_only` / `up_only` pixels carry
    // odd offsets that any missing branch of `borders_transparent` would quantize away.
    let (w, h) = (24usize, 16usize);
    let mut saw_left_only = false;
    let mut saw_up_only = false;

    for clear_hidden in [true, false] {
        for q in [
            Preset::Archival.quality(),
            Preset::Balanced.quality(),
            Preset::Compact.quality(),
            100u8,
        ] {
            let mut pixels = vec![0u8; w * h * 4];
            for y in 0..h {
                for x in 0..w {
                    let i = (y * w + x) * 4;
                    if (4..=5).contains(&x) && (4..=5).contains(&y) {
                        pixels[i..i + 4].copy_from_slice(&[240, 13, 199, 0]);
                    } else {
                        let r = (80 + x * 4 + y * 2) as u8;
                        let g = (90 + x * 2 + y * 4) as u8;
                        let b = (100 + x * 3 + y * 3) as u8;
                        let odd_bump = if (x == 6 && y == 4) || (x == 4 && y == 6) {
                            1u8
                        } else {
                            0u8
                        };
                        pixels[i..i + 4].copy_from_slice(&[
                            r.wrapping_add(odd_bump),
                            g.wrapping_add(odd_bump),
                            b.wrapping_add(odd_bump),
                            255,
                        ]);
                    }
                }
            }
            if clear_hidden {
                clear_hidden_alpha_pixels(&mut pixels, PixelLayout::Rgba8);
            }
            let mask = velvetpng::mask::VisualMask {
                width: w as u32,
                height: h as u32,
                tolerance_scale: vec![1.0; w * h],
            };
            let out = optimize_pixels_lossy(
                &pixels,
                w as u32,
                h as u32,
                PixelLayout::Rgba8,
                q,
                &mask,
                &mut |_, _| {},
            );
            for y in 0..h {
                for x in 0..w {
                    let i = (y * w + x) * 4;
                    let a = pixels[i + 3];
                    let left_zero = x > 0 && pixels[i - 1] == 0;
                    let up_zero = y > 0 && pixels[i - w * 4 + 3] == 0;
                    if a > 0 && left_zero && !up_zero {
                        saw_left_only = true;
                    }
                    if a > 0 && up_zero && !left_zero {
                        saw_up_only = true;
                    }
                    if a > 0 && (left_zero || up_zero) {
                        assert_eq!(
                            &out.reconstructed[i..i + 3],
                            &pixels[i..i + 3],
                            "boundary RGB corrupted at ({x},{y}) q={q} clear_hidden={clear_hidden}"
                        );
                    }
                }
            }
        }
    }
    assert!(saw_left_only, "test must exercise pure left cutout boundary");
    assert!(saw_up_only, "test must exercise pure up cutout boundary");
}

#[test]
fn velvet_lattice_handles_gray_alpha_multi_row_and_degenerate_dimensions() {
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
fn velvet_lattice_keep_recon_false_matches_true_and_quality_sweep_is_smooth() {
    let img = common::portrait_skin_grain(64, 64);
    let mask = compute_visual_mask(&img.pixels, img.width, img.height, PixelLayout::Rgb8);

    // Public raw-pixel path (keep_recon = false) must match full-recon velvet_lattice + encode.
    for q in [0u8, 1, 25, 35, 36, 50, 65, 66, 80, 100] {
        let full = velvet_lattice::optimize(&img.pixels, 64, 64, PixelLayout::Rgb8, q, &mask, &mut |_, _| {});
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

    // Quality monotonicity inside the Compact 4Z tier (66..=100).
    let p66 = velvet_lattice::VelvetLatticeParams::from_quality(66);
    let p80 = velvet_lattice::VelvetLatticeParams::from_quality(80);
    let p100 = velvet_lattice::VelvetLatticeParams::from_quality(100);
    assert!(p66.edge_t > p80.edge_t && p80.edge_t > p100.edge_t);
    assert_eq!(p66.mid_t, p66.edge_t);
    assert_eq!(p80.mid_t, p80.edge_t);
    assert_eq!(p100.mid_t, p100.edge_t);
    assert_eq!(p66.q_smooth, 4);
    assert_eq!(p66.q_mid, 4);
    assert_eq!(p66.q_shadow, 4);
    assert!(p66.freq_tie);
    assert_eq!(p66.couple_spread_x3, 6);
    assert_eq!(p66.max_luma_milli_err, 1800);
    assert_eq!(p66.max_err, 2);
    assert_eq!(p100.max_err, 2);
}

#[test]
fn velvet_lattice_meets_isotropic_quality_and_solid_color_invariants() {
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
        (Preset::Archival, 49.8, 1u8),
        (Preset::Balanced, 49.0, 1u8),
        (Preset::Compact, 45.0, 2u8),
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
fn velvet_lattice_bypasses_1d_constant_and_repeated_rows_losslessly() {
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
fn velvet_lattice_quality_bounds_and_transitions_across_1_to_100() {
    let img = common::portrait_skin_grain(128, 128);
    let mask = compute_visual_mask(&img.pixels, 128, 128, PixelLayout::Rgb8);
    let mut prev_edge_t = 1.0f32;
    for q in 1u8..=100 {
        let p = velvet_lattice::VelvetLatticeParams::from_quality(q);
        let expected_cap = if q <= 65 { 1 } else { 2 };
        assert_eq!(p.max_err, expected_cap, "q={q}");
        assert_eq!(p.q_edge, 1, "q={q} must keep sharp edges lossless (q_edge = 1)");
        assert!(
            p.edge_t > 0.15,
            "q={q} edge_t ({}) must stay strictly above VisualMask floor 0.15",
            p.edge_t
        );
        assert!(
            p.edge_t <= prev_edge_t + 1e-6,
            "q={q} edge_t ({}) must be monotonically non-increasing (prev {prev_edge_t})",
            p.edge_t
        );
        prev_edge_t = p.edge_t;
        if q >= 66 {
            assert_eq!(
                p.mid_t, p.edge_t,
                "q={q} Compact must keep mid_t ({}) equal to edge_t ({})",
                p.mid_t,
                p.edge_t
            );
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
        if q <= 35 {
            assert_eq!(p.q_smooth, 3);
            assert_eq!(p.q_shadow, 1);
            assert_eq!(p.shadow_lo, 45.0);
            assert_eq!(p.shadow_hi, 65.0);
        } else if q <= 65 {
            assert_eq!(p.q_smooth, 3);
            assert_eq!(p.q_mid, 3);
            assert_eq!(p.q_shadow, 3);
            assert_eq!(p.shadow_lo, 0.0);
            assert_eq!(p.shadow_hi, 0.0);
        } else {
            assert_eq!(p.q_smooth, 4);
            assert_eq!(p.q_mid, 4);
            assert_eq!(p.q_shadow, 4);
            assert_eq!(p.shadow_lo, 0.0);
            assert_eq!(p.shadow_hi, 0.0);
            assert!(p.freq_tie);
            assert_eq!(p.couple_spread_x3, 6);
            assert_eq!(p.max_luma_milli_err, 1800);
        }
    }
}

#[test]
fn velvet_lattice_keeps_detail_mask_active_on_all_presets() {
    let img = common::hair_edges_bokeh(128, 128);
    let mask = compute_visual_mask(&img.pixels, img.width, img.height, PixelLayout::Rgb8);
    let (w, h) = (img.width as usize, img.height as usize);
    let (mut prev_det_mae, mut prev_size) = (-1.0f64, usize::MAX);

    for (preset, max_det_mae) in [
        (Preset::Archival, 0.25f64),
        (Preset::Balanced, 0.50f64),
        (Preset::Compact, 0.65f64),
    ] {
        let params = velvet_lattice::VelvetLatticeParams::from_quality(preset.quality());
        let out = optimize_pixels_lossy(
            &img.pixels,
            img.width,
            img.height,
            PixelLayout::Rgb8,
            preset.quality(),
            &mask,
            &mut |_, _| {},
        );
        let png =
            encode_png_from_filtered(img.width, img.height, PixelLayout::Rgb8, &out.filtered, &[], &[], 9)
                .unwrap();

        let (mut protected_px, mut det_sum, mut det_n, mut sm_sum, mut sm_n) =
            (0usize, 0.0f64, 0usize, 0.0f64, 0usize);
        for y in 0..h {
            for x in 0..w {
                let m = mask.at(x, y);
                let i = (y * w + x) * 3;
                let e = (0..3)
                    .map(|c| (out.reconstructed[i + c] as i32 - img.pixels[i + c] as i32).abs())
                    .collect::<Vec<_>>();
                if m < params.edge_t {
                    protected_px += 1;
                    assert_eq!(
                        e,
                        [0, 0, 0],
                        "{preset:?} modified protected edge pixel at ({x},{y}) mask={m:.3} < edge_t={:.3}",
                        params.edge_t
                    );
                }
                let mae_px = (e[0] + e[1] + e[2]) as f64 / 3.0;
                if m < 0.70 {
                    det_sum += mae_px;
                    det_n += 1;
                } else if m >= 0.99 {
                    sm_sum += mae_px;
                    sm_n += 1;
                }
            }
        }
        assert!(
            protected_px > 50,
            "{preset:?} protected too few detail pixels ({protected_px}) with edge_t={:.3}",
            params.edge_t
        );
        let det_mae = det_sum / det_n.max(1) as f64;
        let sm_mae = sm_sum / sm_n.max(1) as f64;
        assert!(
            det_mae < max_det_mae,
            "{preset:?} DetMAE {det_mae:.3} exceeded {max_det_mae:.3} (mask weakened?)"
        );
        assert!(
            det_mae < sm_mae * 0.85,
            "{preset:?} DetMAE {det_mae:.3} must stay well below SmMAE {sm_mae:.3}"
        );
        assert!(
            det_mae >= prev_det_mae,
            "{preset:?} DetMAE {det_mae:.3} unexpectedly lower than previous preset {prev_det_mae:.3}"
        );
        assert!(
            png.len() < prev_size,
            "{preset:?} ({} B) unexpected size jump vs {prev_size} B",
            png.len()
        );
        prev_det_mae = det_mae;
        prev_size = png.len();
    }
}

#[test]
fn velvet_lattice_suppresses_smooth_vignette_shift_and_avoids_compact_inversion() {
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
        bsx.abs() < 0.20 && bsy.abs() < 0.20,
        "Balanced subpixel shift too large on vignette: ({bsx:+.3}, {bsy:+.3}) px"
    );
    assert!(
        csx.abs() < 0.70 && csy.abs() < 0.70,
        "Compact subpixel shift too large on vignette: ({csx:+.3}, {csy:+.3}) px"
    );

    // Verify Archival >= Balanced >= Compact size progression on portrait_skin_grain.
    let port = common::portrait_skin_grain(256, 256);
    let pmask = compute_visual_mask(&port.pixels, 256, 256, PixelLayout::Rgb8);
    let parch = optimize_pixels_lossy(&port.pixels, 256, 256, PixelLayout::Rgb8, Preset::Archival.quality(), &pmask, &mut |_, _| {});
    let pbal = optimize_pixels_lossy(&port.pixels, 256, 256, PixelLayout::Rgb8, Preset::Balanced.quality(), &pmask, &mut |_, _| {});
    let pcmp = optimize_pixels_lossy(&port.pixels, 256, 256, PixelLayout::Rgb8, Preset::Compact.quality(), &pmask, &mut |_, _| {});
    let parch_png = encode_png_from_filtered(256, 256, PixelLayout::Rgb8, &parch.filtered, &[], &[], 6).unwrap();
    let pbal_png = encode_png_from_filtered(256, 256, PixelLayout::Rgb8, &pbal.filtered, &[], &[], 6).unwrap();
    let pcmp_png = encode_png_from_filtered(256, 256, PixelLayout::Rgb8, &pcmp.filtered, &[], &[], 6).unwrap();
    assert!(
        pbal_png.len() < parch_png.len(),
        "Balanced ({} B) must be smaller than Archival ({} B) on portrait",
        pbal_png.len(),
        parch_png.len()
    );
    assert!(
        (pcmp_png.len() as f64) <= (pbal_png.len() as f64) * 0.85,
        "Compact ({} B) should be meaningfully smaller than Balanced ({} B) on portrait",
        pcmp_png.len(),
        pbal_png.len()
    );
}

#[test]
fn velvet_lattice_enforces_3z_odd_lattices_and_alpha_independence() {
    // Non-gray near-neutral Rgba8 ramp in `80..=220` (avoids `-> GrayAlpha8` compaction, stays
    // clear of `0`/`255` boundary fallbacks, and sits strictly above Archival's `shadow_hi = 65`
    // so the `3Z` lattice check exercises every pixel).
    let (w, h) = (128u32, 128u32);
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    let mut rgba_alt_rgb = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let base = (80.0 + 140.0 * ((x + y) as f64 / (w + h - 2) as f64)).round() as u8;
            let r = base.saturating_add(if (x + y) % 3 == 0 { 1 } else { 0 });
            let g = base;
            let b = base.saturating_sub(if y % 4 == 0 { 1 } else { 0 });
            let a = (180.0 + 55.0 * (x as f64 / (w - 1) as f64) + 12.0 * (y as f64 * 0.08).sin())
                .round()
                .clamp(1.0, 254.0) as u8;
            rgba.extend_from_slice(&[r, g, b, a]);
            let alt_r = 240u8.saturating_sub(r);
            let alt_g = (40.0 + 160.0 * (y as f64 / (h - 1) as f64)).round() as u8;
            let alt_b = (60.0 + 140.0 * (x as f64 / (w - 1) as f64)).round() as u8;
            rgba_alt_rgb.extend_from_slice(&[alt_r, alt_g, alt_b, a]);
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
    assert_eq!(full_png, slim_png, "keep_recon=false must match true under VelvetLattice");
    assert_eq!(rep.filter_counts, bal.filter_counts);

    let row_bytes = w as usize * 4;
    let stride = row_bytes + 1;
    let mut rgb_diff_count = 0usize;
    let mut arch_checked_rows = 0usize;
    let mut bal_checked_rows = 0usize;
    let mut arch_nonzero_3z = 0usize;
    let mut bal_nonzero_3z = 0usize;
    for y in 1..h as usize {
        let orig_row = &rgba[y * row_bytes..(y + 1) * row_bytes];
        let orig_prev = &rgba[(y - 1) * row_bytes..y * row_bytes];
        let is_bypass = orig_row == orig_prev || orig_row[4..] == orig_row[..row_bytes - 4];
        if !is_bypass {
            arch_checked_rows += 1;
            bal_checked_rows += 1;
        }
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
            if !is_bypass {
                for c in 0..3 {
                    let ar = arch.filtered[off + c] as i8;
                    assert_eq!(
                        ar % 3,
                        0,
                        "Archival non-bypass residual {ar} off 3Z lattice at ({x},{y},{c})"
                    );
                    if ar != 0 {
                        arch_nonzero_3z += 1;
                    }
                    let br = bal.filtered[off + c] as i8;
                    assert_eq!(
                        br % 3,
                        0,
                        "Balanced non-bypass residual {br} off 3Z lattice at ({x},{y},{c})"
                    );
                    if br != 0 {
                        bal_nonzero_3z += 1;
                    }
                }
            }
            assert_eq!(
                bal.reconstructed[i + 3],
                bal_alt.reconstructed[i + 3],
                "alpha channel must stay independent of RGB at ({x},{y})"
            );
        }
    }
    assert!(
        rgb_diff_count > 5_000,
        "rgba_alt_rgb must produce distinct RGB residuals, got {rgb_diff_count}"
    );
    assert!(arch_checked_rows > 100, "Archival lattice check must not be vacuous");
    assert!(bal_checked_rows > 100, "Balanced lattice check must not be vacuous");
    assert!(arch_nonzero_3z > 100, "Archival must emit nonzero 3Z residuals ({arch_nonzero_3z})");
    assert!(bal_nonzero_3z > 100, "Balanced must emit nonzero 3Z residuals ({bal_nonzero_3z})");
}

#[test]
fn velvet_lattice_enforces_compact_4z_coupling_luma_guard_and_archival_shadow_ramp() {
    // 1. Compact (`q = 80`) on a real-like portrait: every modified RGB pixel must satisfy
    //    `max_err <= 2`, exact BT.601 `|299*er + 587*eg + 114*eb| <= 1800`, and lie on either
    //    `4Z` or `3Z` (luma-spike fallback). Must non-vacuously exercise shared RGB coupling,
    //    nonzero `4Z` residuals, and `3Z` luma-spike fallbacks.
    let img = common::portrait_skin_grain(128, 128);
    let mask = velvetpng::mask::VisualMask {
        width: 128,
        height: 128,
        tolerance_scale: vec![1.0; 128 * 128],
    };
    let cmp = optimize_pixels_lossy(
        &img.pixels,
        128,
        128,
        PixelLayout::Rgb8,
        Preset::Compact.quality(),
        &mask,
        &mut |_, _| {},
    );
    let stride = 128 * 3 + 1;
    let mut nonzero_4z = 0usize;
    let mut coupled_4z = 0usize;
    let mut fallback_3z_only = 0usize;
    for y in 1..128usize {
        for x in 1..128usize {
            let off = y * stride + 1 + x * 3;
            let pi = (y * 128 + x) * 3;
            let r = [
                cmp.filtered[off] as i8,
                cmp.filtered[off + 1] as i8,
                cmp.filtered[off + 2] as i8,
            ];
            let e = [
                cmp.reconstructed[pi] as i32 - img.pixels[pi] as i32,
                cmp.reconstructed[pi + 1] as i32 - img.pixels[pi + 1] as i32,
                cmp.reconstructed[pi + 2] as i32 - img.pixels[pi + 2] as i32,
            ];
            assert!(
                e.iter().all(|&v| v.abs() <= 2),
                "Compact RGB error exceeded ±2 at ({x},{y}): {e:?}"
            );
            let luma_err = (299 * e[0] + 587 * e[1] + 114 * e[2]).abs();
            assert!(
                luma_err <= 1800,
                "Compact RGB luma spike leaked past 1800 milli-LSB at ({x},{y}): e={e:?} luma={luma_err}"
            );
            let on_4z = (0..3).all(|c| r[c] % 4 == 0 || e[c] == 0);
            let on_3z = (0..3).all(|c| r[c] % 3 == 0 || e[c] == 0);
            assert!(on_4z || on_3z, "Compact RGB residual off 4Z/3Z at ({x},{y}): r={r:?} e={e:?}");
            if on_4z && r.iter().any(|&v| v != 0) && r.iter().all(|&v| v % 4 == 0) {
                nonzero_4z += 1;
                if r[0] == r[1] && r[1] == r[2] {
                    coupled_4z += 1;
                }
            }
            if on_3z && !on_4z {
                fallback_3z_only += 1;
                assert!(
                    e.iter().all(|&v| v.abs() <= 1),
                    "Compact 3Z fallback exceeded ±1 at ({x},{y}): {e:?}"
                );
            }
        }
    }
    assert!(nonzero_4z > 1_000, "Compact must emit nonzero 4Z residuals ({nonzero_4z})");
    assert!(coupled_4z > 200, "Compact must exercise shared RGB 4Z coupling ({coupled_4z})");
    assert!(fallback_3z_only > 100, "Compact must exercise 3Z luma-spike fallbacks ({fallback_3z_only})");

    // 1b. Grayscale `Compact` omits the RGB luma-spike guard so `±2` / `4Z` stays active.
    let gray = common::grayscale_portrait(64, 64);
    let gmask = velvetpng::mask::VisualMask {
        width: 64,
        height: 64,
        tolerance_scale: vec![1.0; 64 * 64],
    };
    let gcmp = optimize_pixels_lossy(
        &gray.pixels,
        64,
        64,
        PixelLayout::Gray8,
        Preset::Compact.quality(),
        &gmask,
        &mut |_, _| {},
    );
    let gstride = 64 + 1;
    let mut gray_err2 = 0usize;
    for y in 1..64usize {
        for x in 1..64usize {
            let r = gcmp.filtered[y * gstride + 1 + x] as i8;
            let e = (gcmp.reconstructed[y * 64 + x] as i32 - gray.pixels[y * 64 + x] as i32).abs();
            assert!(r % 4 == 0 || e == 0, "Compact Gray8 residual {r} off 4Z (err={e}) at ({x},{y})");
            assert!(e <= 2, "Compact Gray8 err {e} > 2 at ({x},{y})");
            if e == 2 {
                gray_err2 += 1;
            }
        }
    }
    assert!(gray_err2 > 100, "Compact Gray8 must keep ±2 quantization active ({gray_err2})");

    // 2. Archival IGN transition ramp (`45..65`) and exact BT.601 `luma == 45` boundary.
    let (rw, rh) = (64u32, 32u32);
    let rmask = velvetpng::mask::VisualMask {
        width: rw,
        height: rh,
        tolerance_scale: vec![1.0; (rw * rh) as usize],
    };
    let mut arch_ramp = Vec::with_capacity((rw * rh * 3) as usize);
    for y in 0..rh {
        for x in 0..rw {
            let base = if (x + y) % 2 == 0 { 51u8 } else { 59u8 };
            arch_ramp.extend_from_slice(&[base, base, base]);
        }
    }
    let a_out = optimize_pixels_lossy(
        &arch_ramp,
        rw,
        rh,
        PixelLayout::Rgb8,
        Preset::Archival.quality(),
        &rmask,
        &mut |_, _| {},
    );
    let rstride = rw as usize * 3 + 1;
    let mut a_off_3z = 0usize;
    let mut a_modified = 0usize;
    for y in 1..rh as usize {
        for x in 1..rw as usize {
            let off = y * rstride + 1 + x * 3;
            let pi = (y * rw as usize + x) * 3;
            let r = a_out.filtered[off] as i8;
            if r % 3 != 0 {
                a_off_3z += 1;
            }
            if a_out.reconstructed[pi] != arch_ramp[pi] {
                a_modified += 1;
            }
        }
    }
    assert!(
        a_off_3z > 100 && a_modified > 100,
        "Archival IGN ramp (45..65) must blend both q=1 (off-3Z={a_off_3z}) and q=3 (modified={a_modified})"
    );

    let mut exact45 = Vec::with_capacity((rw * rh * 3) as usize);
    for y in 0..rh {
        for x in 0..rw {
            if ((x / 2) + (y / 2)) % 2 == 0 {
                exact45.extend_from_slice(&[45, 45, 45]);
            } else {
                exact45.extend_from_slice(&[56, 46, 11]);
            }
        }
    }
    let a45 = optimize_pixels_lossy(
        &exact45,
        rw,
        rh,
        PixelLayout::Rgb8,
        Preset::Archival.quality(),
        &rmask,
        &mut |_, _| {},
    );
    assert_eq!(
        a45.reconstructed, exact45,
        "Archival must keep exact BT.601 luma == 45 pixels bit-exact lossless"
    );
}

#[test]
fn velvet_lattice_shadow_caps_and_strict_alpha_independence() {
    // 1. Deep-shadow neutral ramp (luma ~ 15..38, strictly below Archival shadow_lo = 45):
    //    - `Archival` (q = 1..=35): bit-exact lossless (`max_err == 0`, preserving natural grain).
    //    - `Balanced` (q = 36..=65): `3Z` (`max_err <= 1`).
    //    - `Compact` / `q = 100` (q = 66..=100): `4Z` with BT.601 `|luma_err| <= 1800` fallback to `3Z` (`max_err <= 2`).
    let (w, h) = (128u32, 128u32);
    let mut dark_neutral = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h {
        for x in 0..w {
            let base = (15.0 + 23.0 * ((x + y) as f64 / (w + h - 2) as f64)).round() as u8;
            dark_neutral.extend_from_slice(&[base, base, base]);
        }
    }
    let mask = velvetpng::mask::VisualMask {
        width: w,
        height: h,
        tolerance_scale: vec![1.0; (w * h) as usize],
    };
    for q in [Preset::Archival.quality(), Preset::Balanced.quality(), Preset::Compact.quality(), 100u8] {
        let out = optimize_pixels_lossy(
            &dark_neutral,
            w,
            h,
            PixelLayout::Rgb8,
            q,
            &mask,
            &mut |_, _| {},
        );
        let max_err = dark_neutral
            .iter()
            .zip(&out.reconstructed)
            .map(|(&a, &b)| (a as i32 - b as i32).abs())
            .max()
            .unwrap_or(0);
        let expected_max = if q <= 35 { 0 } else if q <= 65 { 1 } else { 2 };
        assert!(
            max_err <= expected_max,
            "deep shadow exceeded MaxE <= {expected_max} at q={q}: max_err={max_err}"
        );
        if q >= 66 {
            let stride = w as usize * 3 + 1;
            for y in 1..h as usize {
                for x in 1..w as usize {
                    let off = y * stride + 1 + x * 3;
                    let pi = (y * w as usize + x) * 3;
                    let r = [
                        out.filtered[off] as i8,
                        out.filtered[off + 1] as i8,
                        out.filtered[off + 2] as i8,
                    ];
                    let e = [
                        out.reconstructed[pi] as i32 - dark_neutral[pi] as i32,
                        out.reconstructed[pi + 1] as i32 - dark_neutral[pi + 1] as i32,
                        out.reconstructed[pi + 2] as i32 - dark_neutral[pi + 2] as i32,
                    ];
                    assert!(
                        (299 * e[0] + 587 * e[1] + 114 * e[2]).abs() <= 1800,
                        "deep shadow luma spike leaked at q={q} ({x},{y}): {e:?}"
                    );
                    assert!(
                        (0..3).all(|c| r[c] % 4 == 0 || e[c] == 0)
                            || (0..3).all(|c| r[c] % 3 == 0 || e[c] == 0),
                        "deep shadow off 4Z/3Z lattice at q={q} ({x},{y}): r={r:?} e={e:?}"
                    );
                }
            }
        }
    }

    // 1b. Steep-step dark region (`luma < 40`, `|o - pred| >= 6`): proves `Archival` stays
    //     bit-exact (`err == 0`), and `Compact` / `q = 100` stay on `4Z`/`3Z` with `|luma_err| <= 1800`.
    let (sw, sh) = (32u32, 16u32);
    let mut steep_dark = Vec::with_capacity((sw * sh * 3) as usize);
    for y in 0..sh {
        for x in 0..sw {
            let v = if ((x / 2) + (y / 2)) % 2 == 0 { 10u8 } else { 31u8 };
            steep_dark.extend_from_slice(&[v, v, v]);
        }
    }
    let smask = velvetpng::mask::VisualMask {
        width: sw,
        height: sh,
        tolerance_scale: vec![1.0; (sw * sh) as usize],
    };
    let arch_steep = optimize_pixels_lossy(
        &steep_dark,
        sw,
        sh,
        PixelLayout::Rgb8,
        Preset::Archival.quality(),
        &smask,
        &mut |_, _| {},
    );
    assert_eq!(
        arch_steep.reconstructed, steep_dark,
        "Archival must keep steep deep-shadow pixels bit-exact lossless"
    );
    let mut saw_shadow_ge3 = 0usize;
    for q in [Preset::Compact.quality(), 100u8] {
        let out = optimize_pixels_lossy(
            &steep_dark,
            sw,
            sh,
            PixelLayout::Rgb8,
            q,
            &smask,
            &mut |_, _| {},
        );
        let stride = sw as usize * 3 + 1;
        for y in 1..sh as usize {
            for x in 1..sw as usize {
                let off = y * stride + 1 + x * 3;
                let pi = (y * sw as usize + x) * 3;
                let r = [
                    out.filtered[off] as i8,
                    out.filtered[off + 1] as i8,
                    out.filtered[off + 2] as i8,
                ];
                let e = [
                    out.reconstructed[pi] as i32 - steep_dark[pi] as i32,
                    out.reconstructed[pi + 1] as i32 - steep_dark[pi + 1] as i32,
                    out.reconstructed[pi + 2] as i32 - steep_dark[pi + 2] as i32,
                ];
                assert!(
                    (299 * e[0] + 587 * e[1] + 114 * e[2]).abs() <= 1800,
                    "steep shadow luma spike leaked at q={q} ({x},{y}): {e:?}"
                );
                assert!(
                    (0..3).all(|c| r[c] % 4 == 0 || e[c] == 0)
                        || (0..3).all(|c| r[c] % 3 == 0 || e[c] == 0),
                    "steep shadow off 4Z/3Z lattice at q={q} ({x},{y}): r={r:?} e={e:?}"
                );
                if r.iter().any(|&v| v.unsigned_abs() >= 3) {
                    saw_shadow_ge3 += 1;
                }
            }
        }
    }
    assert!(saw_shadow_ge3 > 50, "steep shadow test must actually exercise |r| >= 3 ({saw_shadow_ge3})");

    // 2. Varying-RGB vs constant-RGB alpha independence across all three presets (confirming
    //    zero RGB luminance or IGN shadow-transition leakage into semi-transparent alpha).
    //    Use `m = 0.85` (strictly above Archival `edge_t = 0.65`) so every preset is non-vacuous.
    let (tw, th) = (8u32, 4u32);
    let tmask = velvetpng::mask::VisualMask {
        width: tw,
        height: th,
        tolerance_scale: vec![0.85; (tw * th) as usize],
    };
    let mut flat_rgb_a = Vec::with_capacity((tw * th * 4) as usize);
    let mut ramp_rgb_a = Vec::with_capacity((tw * th * 4) as usize);
    for y in 0..th {
        for x in 0..tw {
            let a = if y == 1 && x == 1 { 101u8 } else { 100u8 };
            flat_rgb_a.extend_from_slice(&[0, 0, 0, a]);
            let v = (60 + 2 * x) as u8;
            ramp_rgb_a.extend_from_slice(&[v, v, v, a]);
        }
    }
    for preset in [Preset::Archival, Preset::Balanced, Preset::Compact] {
        let out_flat = optimize_pixels_lossy(
            &flat_rgb_a,
            tw,
            th,
            PixelLayout::Rgba8,
            preset.quality(),
            &tmask,
            &mut |_, _| {},
        );
        let out_ramp = optimize_pixels_lossy(
            &ramp_rgb_a,
            tw,
            th,
            PixelLayout::Rgba8,
            preset.quality(),
            &tmask,
            &mut |_, _| {},
        );
        let mut modified_alpha = 0usize;
        for y in 0..th as usize {
            for x in 0..tw as usize {
                let i = (y * tw as usize + x) * 4 + 3;
                if out_flat.reconstructed[i] != flat_rgb_a[i] {
                    modified_alpha += 1;
                }
                assert_eq!(
                    out_flat.reconstructed[i], out_ramp.reconstructed[i],
                    "{preset:?} RGB values leaked into semi-transparent alpha at ({x},{y})"
                );
            }
        }
        assert!(
            modified_alpha > 0,
            "{preset:?} alpha-independence subtest must actively quantize alpha"
        );
    }

    let mut dark_rgba = Vec::with_capacity((w * h * 4) as usize);
    let mut bright_rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let phase = (x * 5 + y * 3) % 40;
            let tri = if phase < 20 { phase } else { 40 - phase };
            let a = (60 + tri * 7).clamp(1, 254) as u8;
            dark_rgba.extend_from_slice(&[0, 0, 0, a]);
            let rv = (40 + x) as u8;
            bright_rgba.extend_from_slice(&[rv, rv, rv, a]);
        }
    }
    for preset in [Preset::Archival, Preset::Balanced, Preset::Compact] {
        let out_dark = optimize_pixels_lossy(
            &dark_rgba,
            w,
            h,
            PixelLayout::Rgba8,
            preset.quality(),
            &mask,
            &mut |_, _| {},
        );
        let out_bright = optimize_pixels_lossy(
            &bright_rgba,
            w,
            h,
            PixelLayout::Rgba8,
            preset.quality(),
            &mask,
            &mut |_, _| {},
        );
        for y in 0..h as usize {
            for x in 0..w as usize {
                let i = (y * w as usize + x) * 4 + 3;
                let max_a_err = (out_dark.reconstructed[i] as i32 - dark_rgba[i] as i32).abs();
                assert!(max_a_err <= 1, "{preset:?} alpha exceeded MaxE <= 1 at ({x},{y})");
                assert_eq!(
                    out_dark.reconstructed[i], out_bright.reconstructed[i],
                    "{preset:?} RGB luma leaked into alpha at ({x},{y})"
                );
            }
        }
    }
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
