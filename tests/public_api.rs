use std::io::Cursor;
use velvetpng::metadata::{
    ChunkPlacement, MAX_METADATA_CHUNKS, PreservedChunks, RawChunk, parse_and_validate_chunks,
    validate_preserved_chunks,
};
use velvetpng::{
    Error, OptimizationReport, OptimizeConfig, PixelLayout, Preset, optimize_png_bytes,
    optimize_png_bytes_with_progress, optimize_raw_pixels, optimize_raw_pixels_sequential,
    optimize_raw_pixels_sequential_with_metadata, optimize_raw_pixels_with_metadata,
    optimize_raw_pixels_with_metadata_and_progress, optimize_raw_pixels_with_progress,
};

fn encode_test_png(width: u32, height: u32, color_type: png::ColorType, pixels: &[u8]) -> Vec<u8> {
    let mut buf = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut buf, width, height);
        encoder.set_color(color_type);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("header");
        writer.write_image_data(pixels).expect("image data");
    }
    buf
}

fn encode_test_png_with_text(
    width: u32,
    height: u32,
    color_type: png::ColorType,
    pixels: &[u8],
    keyword: &str,
    text: &str,
) -> Vec<u8> {
    let mut buf = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut buf, width, height);
        encoder.set_color(color_type);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .add_text_chunk(keyword.to_string(), text.to_string())
            .expect("text chunk");
        let mut writer = encoder.write_header().expect("header");
        writer.write_image_data(pixels).expect("image data");
    }
    buf
}

fn decode_png_pixels(bytes: &[u8]) -> (u32, u32, png::ColorType, Vec<u8>) {
    let decoder = png::Decoder::new(Cursor::new(bytes));
    let mut reader = decoder.read_info().expect("read_info");
    let mut buf = vec![0u8; reader.output_buffer_size().expect("buf size")];
    let info = reader.next_frame(&mut buf).expect("next_frame");
    buf.truncate(info.buffer_size());
    (info.width, info.height, info.color_type, buf)
}

fn make_noisy_gradient_rgb(width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity((width * height * 3) as usize);
    let mut state: u32 = 0x1234_5678;
    for y in 0..height {
        for x in 0..width {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            let n1 = ((state >> 24) as i32 % 5) - 2;
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            let n2 = ((state >> 24) as i32 % 5) - 2;
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            let n3 = ((state >> 24) as i32 % 5) - 2;

            let r = ((x * 255 / width.max(1)) as i32 + n1).clamp(0, 255) as u8;
            let g = ((y * 255 / height.max(1)) as i32 + n2).clamp(0, 255) as u8;
            let b = (((x + y) * 127 / (width + height).max(1)) as i32 + n3).clamp(0, 255) as u8;
            out.extend_from_slice(&[r, g, b]);
        }
    }
    out
}

#[test]
fn report_savings_percent_handles_edge_cases() {
    let make = |orig, out| OptimizationReport {
        original_bytes: orig,
        output_bytes: out,
        skipped_larger: false,
        width: 1,
        height: 1,
        input_layout: PixelLayout::Rgb8,
        output_layout: PixelLayout::Rgb8,
        filter_counts: [1, 0, 0, 0, 0],
        unique_filtered_symbols: 1,
        zero_residual_pct: 0.0,
        elapsed_ms: 0.0,
    };

    assert!((make(1000, 600).savings_percent() - 40.0).abs() < 1e-9);
    assert!((make(0, 0).savings_percent() - 0.0).abs() < 1e-9);
    assert!((make(100, 125).savings_percent() - (-25.0)).abs() < 1e-9);
}

#[test]
fn optimize_png_bytes_lossless_round_trips_and_reports() {
    let w = 32;
    let h = 24;
    let pixels = make_noisy_gradient_rgb(w, h);
    let input = encode_test_png(w, h, png::ColorType::Rgb, &pixels);

    let mut cfg = OptimizeConfig::from_preset(Preset::Lossless);
    cfg.skip_if_larger = false;

    let mut progress_calls = Vec::new();
    let (out, report) = optimize_png_bytes_with_progress(&input, &cfg, |done, total| {
        progress_calls.push((done, total));
    })
    .expect("lossless optimize should succeed");

    let (dw, dh, ct, decoded) = decode_png_pixels(&out);
    assert_eq!((dw, dh), (w, h));
    assert_eq!(ct, png::ColorType::Rgb);
    assert_eq!(decoded, pixels);

    assert_eq!(report.original_bytes, input.len());
    assert_eq!(report.output_bytes, out.len());
    assert!(!report.skipped_larger);
    assert_eq!((report.width, report.height), (w, h));
    assert_eq!(report.input_layout, PixelLayout::Rgb8);
    assert_eq!(report.output_layout, PixelLayout::Rgb8);
    assert_eq!(report.filter_counts.iter().sum::<u32>(), h);
    assert!((1..=256).contains(&report.unique_filtered_symbols));
    assert!((0.0..=100.0).contains(&report.zero_residual_pct));
    assert!(report.elapsed_ms >= 0.0);
    assert_eq!(progress_calls.last().copied(), Some((h, h)));
}

#[test]
fn optimize_png_bytes_lossy_reports_progress_and_shrinks() {
    let w = 64;
    let h = 64;
    let pixels = make_noisy_gradient_rgb(w, h);
    let input = encode_test_png(w, h, png::ColorType::Rgb, &pixels);

    let cfg = OptimizeConfig::from_preset(Preset::Balanced);
    let mut progress_calls = Vec::new();
    let (out, report) = optimize_png_bytes_with_progress(&input, &cfg, |done, total| {
        progress_calls.push((done, total));
    })
    .expect("lossy optimize should succeed");

    assert!(!progress_calls.is_empty());
    assert_eq!(progress_calls.last().copied(), Some((h, h)));
    for pair in progress_calls.windows(2) {
        assert!(pair[0].0 <= pair[1].0);
    }

    let (dw, dh, _, _) = decode_png_pixels(&out);
    assert_eq!((dw, dh), (w, h));
    assert_eq!(report.output_bytes, out.len());
    assert_eq!(report.original_bytes, input.len());
    assert_eq!(report.filter_counts.iter().sum::<u32>(), h);
    assert!(out.len() <= input.len());
}

#[test]
fn optimize_png_bytes_metadata_and_hidden_alpha_flags() {
    let w = 8;
    let h = 8;
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            if x < 4 {
                rgba.extend_from_slice(&[120, 45, 200, 0]);
            } else {
                rgba.extend_from_slice(&[(x * 20) as u8, (y * 20) as u8, 80, 255]);
            }
        }
    }
    let input = encode_test_png_with_text(w, h, png::ColorType::Rgba, &rgba, "Comment", "velvet");

    // keep_metadata = true, clear_hidden_alpha = true
    let mut cfg_keep = OptimizeConfig::from_preset(Preset::Lossless);
    cfg_keep.skip_if_larger = false;
    cfg_keep.keep_metadata = true;
    cfg_keep.clear_hidden_alpha = true;
    let (out_keep, _) = optimize_png_bytes(&input, &cfg_keep).expect("keep");
    let chunks_keep = parse_and_validate_chunks(&out_keep).expect("chunks keep");
    assert!(chunks_keep.chunks.iter().any(|c| &c.chunk_type == b"tEXt"));
    let (_, _, _, dec_keep) = decode_png_pixels(&out_keep);
    assert_eq!(&dec_keep[0..4], &[0, 0, 0, 0]);

    // keep_metadata = false, clear_hidden_alpha = false
    let mut cfg_strip = OptimizeConfig::from_preset(Preset::Lossless);
    cfg_strip.skip_if_larger = false;
    cfg_strip.keep_metadata = false;
    cfg_strip.clear_hidden_alpha = false;
    let (out_strip, _) = optimize_png_bytes(&input, &cfg_strip).expect("strip");
    let chunks_strip = parse_and_validate_chunks(&out_strip).expect("chunks strip");
    assert!(!chunks_strip.chunks.iter().any(|c| &c.chunk_type == b"tEXt"));
    let (_, _, _, dec_strip) = decode_png_pixels(&out_strip);
    assert_eq!(&dec_strip[0..4], &[120, 45, 200, 0]);
}

#[test]
fn optimize_png_bytes_skip_if_larger_returns_original() {
    // A 1x1 PNG encoded with high compression is hard to shrink further when metadata is kept.
    let mut buf = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut buf, 1, 1);
        encoder.set_color(png::ColorType::Grayscale);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::High);
        let mut writer = encoder.write_header().expect("header");
        writer.write_image_data(&[42]).expect("data");
    }

    let mut cfg = OptimizeConfig::from_preset(Preset::Lossless);
    cfg.compression_level = 1;
    cfg.skip_if_larger = true;
    let (out, report) = optimize_png_bytes(&buf, &cfg).expect("skip_if_larger");
    assert!(report.skipped_larger);
    assert_eq!(out, buf);
    assert_eq!(report.output_bytes, buf.len());
    assert_eq!(report.original_bytes, buf.len());
}

#[test]
fn optimize_png_bytes_strip_never_leaks_metadata_under_skip_if_larger() {
    // 1x1 high-compression PNG with private tEXt + eXIf + sRGB + iCCP (sRGB must drop, iCCP kept).
    let mut base = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut base, 1, 1);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::High);
        let mut writer = encoder.write_header().expect("header");
        writer.write_image_data(&[100, 110, 120]).expect("data");
    }
    let inject = |png_bytes: &[u8], chunks: &[(&[u8; 4], &[u8])]| -> Vec<u8> {
        let mut out = Vec::from(&png_bytes[..8]);
        let mut off = 8usize;
        while off < png_bytes.len() {
            let len = u32::from_be_bytes(png_bytes[off..off + 4].try_into().unwrap()) as usize;
            let ct: [u8; 4] = png_bytes[off + 4..off + 8].try_into().unwrap();
            let end = off + 12 + len;
            out.extend_from_slice(&png_bytes[off..end]);
            if &ct == b"IHDR" {
                for &(t, data) in chunks {
                    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
                    out.extend_from_slice(t);
                    out.extend_from_slice(data);
                    let mut h = crc32fast::Hasher::new();
                    h.update(t);
                    h.update(data);
                    out.extend_from_slice(&h.finalize().to_be_bytes());
                }
            }
            off = end;
        }
        out
    };
    let secret = b"Prompt\0top secret workflow payload";
    let with_meta = inject(
        &base,
        &[
            (b"sRGB", &[0]),
            (b"iCCP", b"ICC\0\0\x78\x9c\x03\x00\x00\x00\x00\x01"),
            (b"tEXt", secret),
            (b"eXIf", b"Exif\0\0MM\0*\0\0\0\x08"),
            (b"pHYs", &[0, 0, 11, 19, 0, 0, 11, 19, 1]),
        ],
    );

    // Case 1: Lossless level 1 re-encode is larger than stripped original; must strip without leaking.
    let mut cfg = OptimizeConfig::from_preset(Preset::Lossless);
    cfg.compression_level = 1;
    cfg.keep_metadata = false;
    cfg.skip_if_larger = true;
    let (out, report) = optimize_png_bytes(&with_meta, &cfg).expect("strip skip_if_larger");
    assert!(!report.skipped_larger, "must report modification when metadata was stripped");
    assert_eq!(report.output_layout, PixelLayout::Rgb8);
    assert_eq!(report.filter_counts, [0; 5]);
    assert!(out.len() < with_meta.len());
    let parsed = velvetpng::metadata::parse_and_validate_chunks(&out).expect("valid output");
    assert!(!parsed.contains(b"tEXt"));
    assert!(!parsed.contains(b"eXIf"));
    assert!(!parsed.contains(b"pHYs"));
    assert!(!parsed.contains(b"sRGB"), "sRGB must be dropped when iCCP is present");
    assert!(parsed.contains(b"iCCP"), "compatible iCCP color chunk must be kept");

    // Case 2: Already-stripped input with no shrink -> returns verbatim with skipped_larger = true
    // and populated attempted-pass diagnostics (matching `OptimizationReport` docs).
    let (out2, report2) = optimize_png_bytes(&out, &cfg).expect("already stripped");
    assert!(report2.skipped_larger);
    assert_eq!(out2, out);
    assert!(report2.filter_counts.iter().sum::<u32>() > 0);

    // Direct `strip_non_color_chunks` rejects invalid IHDR length, APNG `acTL`, and unknown critical chunks.
    let make_chunk = |ct: &[u8; 4], data: &[u8]| -> Vec<u8> {
        let mut c = Vec::with_capacity(12 + data.len());
        c.extend_from_slice(&(data.len() as u32).to_be_bytes());
        c.extend_from_slice(ct);
        c.extend_from_slice(data);
        let mut h = crc32fast::Hasher::new();
        h.update(ct);
        h.update(data);
        c.extend_from_slice(&h.finalize().to_be_bytes());
        c
    };
    let mut bad_ihdr = Vec::from(&velvetpng::metadata::PNG_SIGNATURE[..]);
    bad_ihdr.extend_from_slice(&make_chunk(b"IHDR", &[0; 12]));
    bad_ihdr.extend_from_slice(&make_chunk(b"IDAT", &[0]));
    bad_ihdr.extend_from_slice(&make_chunk(b"IEND", &[]));
    assert!(velvetpng::metadata::strip_non_color_chunks(&bad_ihdr).is_err());

    let with_actl = inject(&base, &[(b"acTL", &[0, 0, 0, 2, 0, 0, 0, 0])]);
    assert!(velvetpng::metadata::strip_non_color_chunks(&with_actl).is_err());

    let with_unknown_crit = inject(&base, &[(b"ABcd", &[1, 2, 3])]);
    assert!(velvetpng::metadata::strip_non_color_chunks(&with_unknown_crit).is_err());

    // Case 3: Input has large tEXt so lossy re-encode < input, yet lossy re-encode >= stripped_orig.
    // Must prefer the strictly smaller lossless stripped original (no unnecessary pixel damage).
    let mut huge_text = b"Comment\0".to_vec();
    huge_text.extend(std::iter::repeat_n(b'A', 4096));
    let with_huge_meta = inject(&base, &[(b"tEXt", &huge_text)]);
    let mut cfg_lossy = OptimizeConfig::from_preset(Preset::Balanced);
    cfg_lossy.compression_level = 1;
    cfg_lossy.keep_metadata = false;
    cfg_lossy.skip_if_larger = true;
    let (out3, rep3) = optimize_png_bytes(&with_huge_meta, &cfg_lossy).expect("strip huge meta");
    assert!(!rep3.skipped_larger);
    assert_eq!(out3, base, "should keep smaller lossless stripped PNG instead of re-encoding");
    assert_eq!(rep3.filter_counts, [0; 5]);
}

#[test]
fn optimize_raw_pixels_compacts_and_validates() {
    let w = 16;
    let h = 16;
    // All-opaque RGBA should compact to Rgb8.
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            rgba.extend_from_slice(&[(x * 16) as u8, (y * 16) as u8, 90, 255]);
        }
    }

    let cfg = OptimizeConfig::from_preset(Preset::Lossless);
    let mut saw_progress = false;
    let (out, report) = optimize_raw_pixels_with_progress(
        &rgba,
        w,
        h,
        PixelLayout::Rgba8,
        &cfg,
        |done, total| {
            if done == total && total == h {
                saw_progress = true;
            }
        },
    )
    .expect("raw optimize should succeed");

    assert!(saw_progress);
    assert_eq!(report.original_bytes, rgba.len());
    assert_eq!(report.output_bytes, out.len());
    assert!(!report.skipped_larger);
    assert_eq!(report.input_layout, PixelLayout::Rgba8);
    assert_eq!(report.output_layout, PixelLayout::Rgb8);

    let (dw, dh, ct, _) = decode_png_pixels(&out);
    assert_eq!((dw, dh), (w, h));
    assert_eq!(ct, png::ColorType::Rgb);

    // Wrong buffer size -> InvalidInputBuffer
    let err = optimize_raw_pixels(&rgba[..10], w, h, PixelLayout::Rgba8, &cfg).unwrap_err();
    assert!(matches!(err, Error::InvalidInputBuffer { .. }));

    // Zero dimensions -> error
    assert!(optimize_raw_pixels(&[], 0, 1, PixelLayout::Gray8, &cfg).is_err());

    // Exceed max_dimensions -> DimensionsExceeded
    let mut small_dim_cfg = cfg.clone();
    small_dim_cfg.max_dimensions = (8, 8);
    let err =
        optimize_raw_pixels(&rgba, w, h, PixelLayout::Rgba8, &small_dim_cfg).unwrap_err();
    assert!(matches!(err, Error::DimensionsExceeded { .. }));

    // Exceed max_decoded_bytes -> MemoryLimitExceeded
    let mut small_mem_cfg = cfg.clone();
    small_mem_cfg.max_decoded_bytes = 32;
    let err =
        optimize_raw_pixels(&rgba, w, h, PixelLayout::Rgba8, &small_mem_cfg).unwrap_err();
    assert!(matches!(err, Error::MemoryLimitExceeded { .. }));

    // Invalid config -> InvalidConfig
    let mut bad_cfg = cfg;
    bad_cfg.quality = 101;
    let err = optimize_raw_pixels(&rgba, w, h, PixelLayout::Rgba8, &bad_cfg).unwrap_err();
    assert!(matches!(err, Error::InvalidConfig(_)));
}

#[test]
fn optimize_raw_pixels_with_metadata_preserves_color_profiles_and_respects_keep_flag() {
    let w = 8u32;
    let h = 8u32;
    // All-gray opaque RGBA: must compact Rgba8 -> Rgb8 but NOT -> Gray8 when iCCP is present.
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let g = ((x + y) * 12) as u8;
            rgba.extend_from_slice(&[g, g, g, 255]);
        }
    }

    let iccp_data = b"DisplayP3\0\0\x78\x9c\x03\x00\x00\x00\x00\x01".to_vec();
    let metadata = PreservedChunks {
        chunks: vec![
            RawChunk {
                chunk_type: *b"sRGB",
                data: vec![0],
                placement: ChunkPlacement::BeforeIdat,
            },
            RawChunk {
                chunk_type: *b"iCCP",
                data: iccp_data.clone(),
                placement: ChunkPlacement::AfterIdat, // must normalize to BeforeIdat
            },
            RawChunk {
                chunk_type: *b"cICP",
                data: vec![9, 16, 0, 1],
                placement: ChunkPlacement::AfterIdat,
            },
            RawChunk {
                chunk_type: *b"mDCV",
                data: vec![0; 24],
                placement: ChunkPlacement::AfterIdat,
            },
            RawChunk {
                chunk_type: *b"mDCV",
                data: vec![1; 24],
                placement: ChunkPlacement::AfterIdat, // singleton dedup: first wins
            },
            RawChunk {
                chunk_type: *b"cLLI",
                data: vec![0; 8],
                placement: ChunkPlacement::AfterIdat,
            },
            RawChunk {
                chunk_type: *b"cLLI",
                data: vec![1; 8],
                placement: ChunkPlacement::AfterIdat, // singleton dedup: first wins
            },
            RawChunk {
                chunk_type: *b"pHYs",
                data: vec![0, 0, 11, 19, 0, 0, 11, 19, 1],
                placement: ChunkPlacement::AfterIdat, // must normalize to BeforeIdat
            },
            RawChunk {
                chunk_type: *b"pHYs",
                data: vec![9; 9],
                placement: ChunkPlacement::AfterIdat, // singleton dedup: first wins
            },
            RawChunk {
                chunk_type: *b"oFFs",
                data: vec![0, 0, 0, 1, 0, 0, 0, 2, 0],
                placement: ChunkPlacement::AfterIdat, // must normalize to BeforeIdat
            },
            RawChunk {
                chunk_type: *b"oFFs",
                data: vec![9; 9],
                placement: ChunkPlacement::AfterIdat, // singleton dedup: first wins
            },
            RawChunk {
                chunk_type: *b"eXIf",
                data: b"Exif\0\0first".to_vec(),
                placement: ChunkPlacement::AfterIdat,
            },
            RawChunk {
                chunk_type: *b"eXIf",
                data: b"Exif\0\0dup".to_vec(),
                placement: ChunkPlacement::AfterIdat, // singleton dedup: first wins
            },
            RawChunk {
                chunk_type: *b"tEXt",
                data: b"Software\0VelvetTest".to_vec(),
                placement: ChunkPlacement::AfterIdat,
            },
            RawChunk {
                chunk_type: *b"tEXt",
                data: b"Author\0Second".to_vec(),
                placement: ChunkPlacement::AfterIdat, // non-singleton: both survive
            },
            // Critical/excluded/APNG/unsafe chunks must be excluded even when supplied manually.
            RawChunk {
                chunk_type: *b"IHDR",
                data: vec![0; 13],
                placement: ChunkPlacement::BeforeIdat,
            },
            RawChunk {
                chunk_type: *b"IDAT",
                data: vec![0; 4],
                placement: ChunkPlacement::BeforeIdat,
            },
            RawChunk {
                chunk_type: *b"IEND",
                data: vec![],
                placement: ChunkPlacement::AfterIdat,
            },
            RawChunk {
                chunk_type: *b"acTL",
                data: vec![0, 0, 0, 2, 0, 0, 0, 0],
                placement: ChunkPlacement::BeforeIdat,
            },
            RawChunk {
                chunk_type: *b"tRNS",
                data: vec![0, 0, 0, 0, 0, 0],
                placement: ChunkPlacement::BeforeIdat,
            },
            RawChunk {
                chunk_type: *b"Foob",
                data: b"unsafe".to_vec(),
                placement: ChunkPlacement::BeforeIdat,
            },
        ],
        has_trns: false,
    };

    let mut cfg_keep = OptimizeConfig::from_preset(Preset::Balanced);
    cfg_keep.keep_metadata = true;
    let mut progress_calls = Vec::new();
    let (out_keep, rep_keep) = optimize_raw_pixels_with_metadata_and_progress(
        &rgba,
        w,
        h,
        PixelLayout::Rgba8,
        &cfg_keep,
        &metadata,
        |done, total| progress_calls.push((done, total)),
    )
    .expect("raw with metadata keep");

    assert_eq!(progress_calls.last().copied(), Some((h, h)));
    assert_eq!(rep_keep.input_layout, PixelLayout::Rgba8);
    assert_eq!(rep_keep.output_layout, PixelLayout::Rgb8);

    // Output must decode cleanly via standard PNG decoder.
    let (dw, dh, dct, _) = decode_png_pixels(&out_keep);
    assert_eq!((dw, dh, dct), (w, h, png::ColorType::Rgb));

    let parsed = parse_and_validate_chunks(&out_keep).expect("valid output png");
    let iccp = parsed.chunks.iter().find(|c| &c.chunk_type == b"iCCP").expect("iCCP");
    assert_eq!(iccp.data, iccp_data);
    assert_eq!(iccp.placement, ChunkPlacement::BeforeIdat);
    assert!(!parsed.contains(b"sRGB"), "iCCP must suppress sRGB");
    assert_eq!(
        parsed.chunks.iter().find(|c| &c.chunk_type == b"cICP").unwrap().placement,
        ChunkPlacement::BeforeIdat
    );
    let mdcvs: Vec<_> = parsed.chunks.iter().filter(|c| &c.chunk_type == b"mDCV").collect();
    assert_eq!(mdcvs.len(), 1);
    assert_eq!(mdcvs[0].data, vec![0; 24]);
    assert_eq!(mdcvs[0].placement, ChunkPlacement::BeforeIdat);
    let cllis: Vec<_> = parsed.chunks.iter().filter(|c| &c.chunk_type == b"cLLI").collect();
    assert_eq!(cllis.len(), 1);
    assert_eq!(cllis[0].data, vec![0; 8]);
    assert_eq!(cllis[0].placement, ChunkPlacement::BeforeIdat);
    let physs: Vec<_> = parsed.chunks.iter().filter(|c| &c.chunk_type == b"pHYs").collect();
    assert_eq!(physs.len(), 1);
    assert_eq!(physs[0].data, vec![0, 0, 11, 19, 0, 0, 11, 19, 1]);
    assert_eq!(physs[0].placement, ChunkPlacement::BeforeIdat);
    let offss: Vec<_> = parsed.chunks.iter().filter(|c| &c.chunk_type == b"oFFs").collect();
    assert_eq!(offss.len(), 1);
    assert_eq!(offss[0].data, vec![0, 0, 0, 1, 0, 0, 0, 2, 0]);
    assert_eq!(offss[0].placement, ChunkPlacement::BeforeIdat);
    let exifs: Vec<_> = parsed.chunks.iter().filter(|c| &c.chunk_type == b"eXIf").collect();
    assert_eq!(exifs.len(), 1);
    assert_eq!(exifs[0].data, b"Exif\0\0first");
    assert_eq!(exifs[0].placement, ChunkPlacement::AfterIdat);
    let texts: Vec<_> = parsed.chunks.iter().filter(|c| &c.chunk_type == b"tEXt").collect();
    assert_eq!(texts.len(), 2);
    assert!(texts.iter().all(|c| c.placement == ChunkPlacement::AfterIdat));
    assert!(!parsed.contains(b"acTL"));
    assert!(!parsed.contains(b"tRNS"));
    assert!(!parsed.contains(b"Foob"));

    // keep_metadata = false must still preserve color chunks and block ->Gray8, while stripping tEXt/eXIf/pHYs/oFFs.
    let mut cfg_strip = OptimizeConfig::from_preset(Preset::Lossless);
    cfg_strip.keep_metadata = false;
    let (out_strip, rep_strip) =
        optimize_raw_pixels_with_metadata(&rgba, w, h, PixelLayout::Rgba8, &cfg_strip, &metadata)
            .expect("raw with metadata strip");
    assert_eq!(rep_strip.output_layout, PixelLayout::Rgb8);
    let (sdw, sdh, sct, _) = decode_png_pixels(&out_strip);
    assert_eq!((sdw, sdh, sct), (w, h, png::ColorType::Rgb));
    let parsed_strip = parse_and_validate_chunks(&out_strip).expect("valid stripped png");
    assert!(parsed_strip.contains(b"iCCP"));
    assert!(parsed_strip.contains(b"cICP"));
    assert!(parsed_strip.contains(b"mDCV"));
    assert!(parsed_strip.contains(b"cLLI"));
    assert!(!parsed_strip.contains(b"sRGB"));
    assert!(!parsed_strip.contains(b"tEXt"));
    assert!(!parsed_strip.contains(b"eXIf"));
    assert!(!parsed_strip.contains(b"pHYs"));
    assert!(!parsed_strip.contains(b"oFFs"));

    // Sequential raw APIs match default raw APIs byte-for-byte.
    let (seq_plain, _) =
        optimize_raw_pixels_sequential(&rgba, w, h, PixelLayout::Rgba8, &cfg_keep).unwrap();
    let (def_plain, _) =
        optimize_raw_pixels(&rgba, w, h, PixelLayout::Rgba8, &cfg_keep).unwrap();
    assert_eq!(seq_plain, def_plain);
    let (seq_meta, _) = optimize_raw_pixels_sequential_with_metadata(
        &rgba,
        w,
        h,
        PixelLayout::Rgba8,
        &cfg_keep,
        &metadata,
    )
    .unwrap();
    assert_eq!(seq_meta, out_keep);
}

#[test]
fn optimize_raw_pixels_with_metadata_validates_caller_chunks() {
    let px = vec![42u8; 4 * 4 * 3];
    let cfg = OptimizeConfig::from_preset(Preset::Lossless);

    // Non-ASCII chunk type must be rejected.
    let bad_type = PreservedChunks {
        chunks: vec![RawChunk {
            chunk_type: *b"t1Xt",
            data: vec![],
            placement: ChunkPlacement::AfterIdat,
        }],
        has_trns: false,
    };
    assert!(matches!(
        optimize_raw_pixels_with_metadata(&px, 4, 4, PixelLayout::Rgb8, &cfg, &bad_type),
        Err(Error::InvalidPng(_))
    ));

    // Chunk count exactly at MAX_METADATA_CHUNKS must pass; +1 must fail.
    let at_limit = PreservedChunks {
        chunks: (0..MAX_METADATA_CHUNKS)
            .map(|_| RawChunk {
                chunk_type: *b"tEXt",
                data: vec![],
                placement: ChunkPlacement::AfterIdat,
            })
            .collect(),
        has_trns: false,
    };
    assert!(validate_preserved_chunks(&at_limit, MAX_METADATA_CHUNKS * 1024).is_ok());

    let flood = PreservedChunks {
        chunks: (0..=MAX_METADATA_CHUNKS)
            .map(|_| RawChunk {
                chunk_type: *b"tEXt",
                data: vec![],
                placement: ChunkPlacement::AfterIdat,
            })
            .collect(),
        has_trns: false,
    };
    assert!(matches!(
        optimize_raw_pixels_with_metadata(&px, 4, 4, PixelLayout::Rgb8, &cfg, &flood),
        Err(Error::MemoryLimitExceeded { .. })
    ));

    // Cumulative overhead-charged byte cap rejects multiple small chunks without allocating 32 MiB.
    let overhead = std::mem::size_of::<RawChunk>() + 12;
    let two_tiny = PreservedChunks {
        chunks: vec![
            RawChunk {
                chunk_type: *b"tEXt",
                data: vec![b'a'; 8],
                placement: ChunkPlacement::AfterIdat,
            },
            RawChunk {
                chunk_type: *b"tEXt",
                data: vec![b'b'; 8],
                placement: ChunkPlacement::AfterIdat,
            },
        ],
        has_trns: false,
    };
    // Raw payload sum is 16 bytes, but charged total is 2 * (8 + overhead).
    assert!(validate_preserved_chunks(&two_tiny, 2 * (8 + overhead) - 1).is_err());
    assert!(validate_preserved_chunks(&two_tiny, 2 * (8 + overhead)).is_ok());
}

#[test]
fn raw_pixels_individual_color_chunks_grayscale_guard() {
    let gray_rgb: Vec<u8> = [128u8; 4 * 4 * 3].to_vec();
    let cfg = OptimizeConfig::from_preset(Preset::Lossless);

    // Each of iCCP, cICP, mDCV, and legacy mDCv individually blocks ->Gray8 compaction.
    for (tag, data) in [
        (*b"iCCP", b"P3\0\0\x78\x9c\x03\x00\x00\x00\x00\x01".to_vec()),
        (*b"cICP", vec![9, 16, 0, 1]),
        (*b"mDCV", vec![0; 24]),
        (*b"mDCv", vec![0; 24]),
    ] {
        let meta = PreservedChunks {
            chunks: vec![RawChunk {
                chunk_type: tag,
                data,
                placement: ChunkPlacement::BeforeIdat,
            }],
            has_trns: false,
        };
        let (out, rep) =
            optimize_raw_pixels_with_metadata(&gray_rgb, 4, 4, PixelLayout::Rgb8, &cfg, &meta)
                .unwrap();
        assert_eq!(rep.output_layout, PixelLayout::Rgb8, "{tag:?} must block ->Gray8");
        assert!(parse_and_validate_chunks(&out).unwrap().contains(&tag));
    }

    // sRGB, cLLI, and legacy cLLi alone allow ->Gray8 compaction and survive.
    for (tag, data) in [
        (*b"sRGB", vec![0]),
        (*b"cLLI", vec![0; 8]),
        (*b"cLLi", vec![0; 8]),
    ] {
        let meta = PreservedChunks {
            chunks: vec![RawChunk {
                chunk_type: tag,
                data,
                placement: ChunkPlacement::BeforeIdat,
            }],
            has_trns: false,
        };
        let (out, rep) =
            optimize_raw_pixels_with_metadata(&gray_rgb, 4, 4, PixelLayout::Rgb8, &cfg, &meta)
                .unwrap();
        assert_eq!(rep.output_layout, PixelLayout::Gray8, "{tag:?} alone should allow ->Gray8");
        assert!(parse_and_validate_chunks(&out).unwrap().contains(&tag));
    }
}
