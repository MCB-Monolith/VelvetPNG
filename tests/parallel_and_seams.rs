mod common;

use velvetpng::config::{OptimizeConfig, PixelLayout, Preset};
use velvetpng::engine::velvet_lattice;
use velvetpng::mask::compute_visual_mask;
use velvetpng::{
    optimize_png_bytes, optimize_png_bytes_sequential, optimize_raw_pixels,
    optimize_raw_pixels_sequential, optimize_raw_pixels_sequential_with_metadata,
    optimize_raw_pixels_with_metadata,
};
use velvetpng::metadata::{ChunkPlacement, PreservedChunks, RawChunk};

#[test]
fn velvet_lattice_is_strictly_deterministic_and_sequential_matches_default() {
    for img in [
        common::portrait_skin_grain(256, 256), // 65,536 px -> triggers parallel VisualMask strips
        common::hair_edges_bokeh(320, 220),    // 70,400 px -> uneven final strip
        common::alpha_cutout_feather(256, 256),
        common::microtexture_pores(128, 128),  // < 65,536 px -> sequential VisualMask path
    ] {
        let png = common::encode_reference_png(&img.pixels, img.width, img.height, img.color_type);
        for preset in [Preset::Lossless, Preset::Archival, Preset::Balanced, Preset::Compact] {
            let mut cfg = OptimizeConfig::from_preset(preset);
            cfg.skip_if_larger = false;

            let (seq_a, rep_seq) = optimize_png_bytes_sequential(&png, &cfg).unwrap();
            let (par_a, rep_par) = optimize_png_bytes(&png, &cfg).unwrap();
            let (par_b, _) = optimize_png_bytes(&png, &cfg).unwrap();

            assert_eq!(
                seq_a, par_a,
                "sequential vs default mismatch on {} {preset:?}",
                img.name
            );
            assert_eq!(
                par_a, par_b,
                "non-deterministic output on {} {preset:?}",
                img.name
            );
            assert_eq!(rep_seq.filter_counts, rep_par.filter_counts);

            // Symmetric raw-pixel sequential vs default parity (including metadata path).
            let raw_layout = match img.color_type {
                png::ColorType::Grayscale => PixelLayout::Gray8,
                png::ColorType::GrayscaleAlpha => PixelLayout::GrayAlpha8,
                png::ColorType::Rgb => PixelLayout::Rgb8,
                png::ColorType::Rgba => PixelLayout::Rgba8,
                _ => unreachable!(),
            };
            let (raw_seq, rep_rseq) =
                optimize_raw_pixels_sequential(&img.pixels, img.width, img.height, raw_layout, &cfg)
                    .unwrap();
            let (raw_par, rep_rpar) =
                optimize_raw_pixels(&img.pixels, img.width, img.height, raw_layout, &cfg).unwrap();
            assert_eq!(
                raw_seq, raw_par,
                "raw sequential vs default mismatch on {} {preset:?}",
                img.name
            );
            assert_eq!(rep_rseq.filter_counts, rep_rpar.filter_counts);

            let meta = PreservedChunks {
                chunks: vec![RawChunk {
                    chunk_type: *b"tEXt",
                    data: b"Comment\0seq".to_vec(),
                    placement: ChunkPlacement::AfterIdat,
                }],
                has_trns: false,
            };
            let (rm_seq, _) = optimize_raw_pixels_sequential_with_metadata(
                &img.pixels,
                img.width,
                img.height,
                raw_layout,
                &cfg,
                &meta,
            )
            .unwrap();
            let (rm_par, _) = optimize_raw_pixels_with_metadata(
                &img.pixels,
                img.width,
                img.height,
                raw_layout,
                &cfg,
                &meta,
            )
            .unwrap();
            assert_eq!(
                rm_seq, rm_par,
                "raw+meta sequential vs default mismatch on {} {preset:?}",
                img.name
            );
            let rm_chunks = velvetpng::metadata::parse_and_validate_chunks(&rm_par).unwrap();
            assert!(
                rm_chunks.contains(b"tEXt"),
                "tEXt chunk lost on {} {preset:?}",
                img.name
            );
        }
    }

    // Parallel-threshold (>= 65,536 px) all-gray RGB with iCCP must keep Rgb8 on both paths.
    let gray_big = vec![120u8; 256 * 256 * 3];
    let iccp_meta = PreservedChunks {
        chunks: vec![RawChunk {
            chunk_type: *b"iCCP",
            data: b"DisplayP3\0\0\x78\x9c\x03\x00\x00\x00\x00\x01".to_vec(),
            placement: ChunkPlacement::BeforeIdat,
        }],
        has_trns: false,
    };
    let cfg = OptimizeConfig::from_preset(Preset::Balanced);
    let (bs, rs) = optimize_raw_pixels_sequential_with_metadata(
        &gray_big,
        256,
        256,
        PixelLayout::Rgb8,
        &cfg,
        &iccp_meta,
    )
    .unwrap();
    let (bp, rp) = optimize_raw_pixels_with_metadata(
        &gray_big,
        256,
        256,
        PixelLayout::Rgb8,
        &cfg,
        &iccp_meta,
    )
    .unwrap();
    assert_eq!(bs, bp);
    assert_eq!(rs.output_layout, PixelLayout::Rgb8);
    assert_eq!(rp.output_layout, PixelLayout::Rgb8);
    assert!(velvetpng::metadata::parse_and_validate_chunks(&bp).unwrap().contains(b"iCCP"));
}

#[test]
fn visual_mask_strip_boundaries_are_consistent_and_bounded() {
    for (w, h) in [(3u32, 65u32), (17u32, 64u32), (64u32, 66u32), (128u32, 129u32), (512u32, 130u32)] {
        let img = common::portrait_skin_grain(w, h);
        let mask = compute_visual_mask(&img.pixels, w, h, PixelLayout::Rgb8);
        assert_eq!(mask.tolerance_scale.len(), (w * h) as usize);
        for &v in &mask.tolerance_scale {
            assert!((0.15..=1.0).contains(&v), "out-of-range mask value {v} on {w}x{h}");
        }
        // Check VelvetLattice runs cleanly across strip-boundary heights without seams or panics.
        let out = velvet_lattice::optimize(
            &img.pixels,
            w,
            h,
            PixelLayout::Rgb8,
            Preset::Balanced.quality(),
            &mask,
            &mut |_, _| {},
        );
        assert_eq!(out.reconstructed.len(), img.pixels.len());
    }
}
