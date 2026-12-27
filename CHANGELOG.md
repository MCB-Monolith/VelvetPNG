# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.2.1] - 2026-12-27

### Added
- `metadata::strip_non_color_chunks` helper to strip non-color ancillary metadata chunks directly without decompressing or modifying `IHDR`, `PLTE`, `tRNS`, `bKGD`, `hIST`, `sBIT`, `sPLT`, `IDAT`, or `IEND` (preserving compatible color chunks, resolving `iCCP` over `sRGB`, and deduplicating singleton color chunks).
- `repository` and `readme` package metadata in `Cargo.toml` for crates.io publishing.
- Zone-split quality metrics (`Detail: mask < 0.7`, `Smooth: mask >= 0.7`) in `examples/eval_suite.rs` and `README.md`.
- Regression tests covering `--strip` / `keep_metadata = false` under `skip_if_larger = true` (library and CLI, in-place and `-o`) and Unix `user.*` extended attribute preservation on in-place overwrite.

### Fixed
- **Metadata leak under `--strip` / `keep_metadata = false` with `skip_if_larger = true`:** `optimize_png_bytes_internal` no longer returns unstripped raw input bytes when re-encoding does not shrink the file. Instead, it strips non-color ancillary chunks via `metadata::strip_non_color_chunks` and compares the re-encoded output against the stripped lossless size (`skipped_larger = false` when chunks were removed so the CLI writes the stripped file and reports real savings).
- **Unix extended attribute loss on in-place overwrite:** `write_file_atomic` now preserves non-privileged extended attributes (e.g., `user.xdg.tags`, ratings, comments) via optional Unix-only `xattr 1.7` (enabled solely under the `cli` feature; zero extra dependencies for library builds).

## [0.2.0] - 2026-12-27

### Added
- Raw-pixel metadata and sequential APIs: `optimize_raw_pixels_sequential`, `optimize_raw_pixels_with_metadata`, `optimize_raw_pixels_with_metadata_and_progress`, `optimize_raw_pixels_sequential_with_metadata`, and `metadata::validate_preserved_chunks`.
- PNG Third Edition HDR color-chunk preservation (`mDCV`, `cLLI`, plus legacy lowercase aliases `mDCv`, `cLLi`); RGB-to-grayscale compaction is skipped whenever `iCCP`, `cICP`, `mDCV`, or `mDCv` is present.
- Lossless per-row 1D bypass in `VelvetAvg` on `y >= 1`: exact `Up` for repeated rows (`orig_row == prev_row`), exact `Paeth` for horizontally constant rows when `prev_row` is also horizontally constant, and exact `Sub` fallback when `prev_row` varies horizontally.
- Sub-unity-gain 2D isotropic leaky error feedback (`SD_DECAY = 0.75`, active for `q >= 26`, loop DC gain `<= 1.0`) with zero extra allocation when disabled and `max_e_clamp` alignment inside the feedback path.
- Large `1920x1080` gradient benchmarks and least-squares `Shift(dx,dy)px` reporting in `examples/eval_suite.rs`, plus expanded bypass, alpha/hidden-RGB, `keep_recon`, and `q = 1..=100` invariant tests in `tests/engine_invariants.rs`.

### Changed
- Re-tuned `VelvetAvg` knots for clear `Balanced` vs `Compact` separation and reduced rising-slope lag/shift without integer-3 deadzone resonance:
  - `Balanced` (`q = 50`): `q_smooth = 4.0`, `dz_smooth = 2.5`, `dither_amp = 0.65`, `sd_gain = 0.20` (loop DC gain `0.80`), `MaxE <= 2`.
  - `Compact` (`q = 80`): `q_smooth = 5.0`, `dz_smooth = 3.5`, `dither_amp = 0.70`, `sd_gain = 0.25` (loop DC gain `1.00`), `MaxE <= 3`.
  - `Max` (`q = 100`): `q_smooth = 6.0`, `dz_smooth = 4.5`, `dither_amp = 0.75`, `sd_gain = 0.25` (loop DC gain `1.00`), `MaxE <= 4`.
- Trade-off: `Balanced` and `Compact` sacrifice modest compression/encoding speed and higher synthetic-gradient `MaxJ` (`4` / `5`) to reduce deadzone lag and subpixel shift (`sky_gradient_1080p` is now exact `9,339 B` / `PSNR = inf`; `studio_vignette_1080p` restores monotonic `8.3% -> 10.9% -> 26.2%` progression).
- Updated `Preset::Compact` docstring and `README.md` benchmarks, mechanisms, and known limitations.

### Fixed
- Eliminated `Balanced -> Compact` size inversion on smooth 2D radial vignettes and `sky_gradient_1080p` bloat under `Average` + dithering.
- Eliminated redundant full-row copy/swap on the `Up` bypass path and direct `orig_row -> recon` copy on `Paeth`/`Sub` bypass when `keep_recon = true`.

## [0.1.0] - 2026-12-25

- Initial public release of VelvetPNG (`#![forbid(unsafe_code)]`, pure-Rust perceptual truecolor PNG optimizer with `VelvetAvg` engine, `VisualMask`, IGN dithering, `flate2`/`zlib-rs`, CLI, and optional `parallel` feature).
