# VelvetPNG

Pure-Rust (`#![forbid(unsafe_code)]`) perceptual near-lossless truecolor PNG optimizer for photographs, smooth tonal gradients, and fine microtextures (skin transitions, specular catchlights, eyes, hair strands, eyelashes, pores, subtle grain, and bokeh).

Dual-licensed under `MIT OR Apache-2.0`.

## Overview & Design

`velvetpng` keeps outputs in continuous 8-bit truecolor (`Gray8`, `GrayAlpha8`, `Rgb8`, or `Rgba8`, automatically compacted whenever lossless) without palette quantization, preserving continuous tonal depth across hundreds of thousands of colors.

### Production Engine (`src/engine/velvet_lattice.rs` — `VelvetLattice`)

- **Strictly 2D Isotropic `Average` + Zero-Deadzone Odd Residual Lattices**: Uses PNG `Average` (`(left + up) >> 1`) on every non-bypassed scanline `y >= 1` (`Sub` on row `0`) across all lossy qualities `1..=100` to avoid directional/diagonal contour-plateau banding, paired with **odd integer residual lattices (`3Z`, `5Z`), zero deadzone clipping, and zero frequency-guided tie-breaking bias**. Because odd lattices have no equidistant midpoint ties, systematic `r = +1 -> 0` tie-snap bias and subpixel shift are eliminated while natural film grain variance is preserved across smooth gradients and deep shadows.
- **Lossless 1D Row Bypass**: On `y >= 1`, skips lossy quantization and emits exact `Up` when `orig_row == prev_row` (`100%` zero residuals, no redundant row copy). When `orig_row` is horizontally constant (`orig_row[bpp..] == orig_row[..row_bytes - bpp]`), emits exact `Paeth` (column-0 vertical delta + zeros) if `prev_row` is also horizontally constant, or falls back to exact `Sub` (column-0 raw pixel + zeros) when `prev_row` varies horizontally. This keeps 1D vertical gradients, letterbox bars, and flat cutout rows bit-exact (`PSNR = inf`, zero bias).
- **Degenerate Width Handling**: When `width <= 1`, every pixel has `x == 0`, so `VelvetLattice` delegates directly to lossless adaptive filtering (`Up` on `y >= 1`).
- **Always-Active Alpha-Aware Perceptual Visual Mask (`src/mask.rs`)**: Computes Sobel gradient magnitude, 4-neighbor Laplacian detail energy, opponent chroma gradients, and alpha-boundary gradients with 3×3 max dilation in bounded horizontal strips (`STRIP_ROWS = 64`) with reusable per-worker row scratch buffers. Every lossy quality `1..=100` keeps `q_edge = 1` (bit-exact lossless sharp details) and a monotonically non-increasing threshold `edge_t > 0.15`: `0.85 -> 0.65 (Archival) -> 0.36 -> 0.35 -> 0.30 (Balanced) -> 0.25 -> 0.22 (Compact) -> 0.18 (q=100)`.
- **IGN-Ramped Shadow Protection**: `Archival` protects deep shadows bit-exact (`q_shadow = 1` for `luma <= 45.0`), blending smoothly to `3Z` over `45.0..65.0` via deterministic Interleaved Gradient Noise (`ign_unit`). `Compact` keeps deep shadows on `3Z` (`q_shadow = 3`, `MaxE <= 1` for `luma <= 40.0`), blending smoothly to `5Z` over `40.0..72.0` so there is no visible luminance seam.
- **Alpha & Cutout-Boundary Protection**: Strictly pins `x == 0`, `alpha == 0`, `alpha == 255`, RGB channels under `alpha == 0`, and non-transparent (`a > 0`) RGB pixels directly adjacent (`left` or `up`) to `alpha == 0`. On non-bypass rows, semi-transparent alpha (`1..=254`) snaps independently onto `2Z` (`clamp(1, 254)`, `MaxE <= 1`) without consulting RGB luminance or shadow IGN transitions (it still consults `VisualMask` `edge_t` where `q_edge = 1`, and 1D lossless bypass checks full-row RGB+A equality/constancy).
- **Compression**: Compacts color layouts losslessly when exact and encodes with `flate2` (`zlib-rs`).

## Presets

| Preset | Quality | Quality Band | Lattice & Filter | `edge_t` (`q_edge = 1`) | Shadow Protection (`ign_unit` ramp) | Strict `MaxE` | Intended Use |
| --- | :---: | :---: | --- | :---: | :---: | :---: | --- |
| `lossless` | `0` | `0` | Bit-exact adaptive | all (`PSNR = inf`) | all lossless | `0` | Bit-exact layout compaction, metadata control, optimal adaptive filtering (preserves hidden RGB under `alpha == 0` unless explicitly cleared) |
| `archival` | `25` | `1..=35` | `3Z`, `Average` (no deadzone) | `0.65` (`0.85..0.36`) | `q_shadow = 1` (`45..65`) | `<= 1` (`0` in deep shadows) | Near-transparent archival photography & portraits with lossless deep shadows and wide detail protection |
| `balanced` | `50` | `36..=65` | `3Z`, `Average` (no deadzone) | `0.30` (`0.35..0.25`) | none (`3Z` everywhere) | `<= 1` (`PSNR ~50.0 dB`) | Everyday photos and renders preserving natural grain with minimal subpixel shift |
| `compact` | `80` | `66..=100` | `5Z`/`3Z`/`1Z`, `Average` (no deadzone) | `0.22` (`0.25..0.18`) | `q_shadow = 3` (`40..72`) | `<= 2` (`<= 1` mid/shadow, `0` edge) | Higher compression above `balanced` without deadzone plateauing (`mid_t`: `0.85` at `66` → `0.55` at `80` → `0.35` at `100`) |

## Benchmark Results

Measured in `--release` via `cargo run --release --example eval_suite` (`skip_if_larger = false` in harness to expose raw engine behavior on tiny/degenerate inputs; `eval_suite` emits 200% zoomed crops and 16× amplified difference maps into `eval_artifacts/final_presets`):

| Image | Preset | Orig (B) | Out (B) | Saved % | Time (ms) | Uniq Colors | PSNR (dB) | MSE | MaxE | Min/Max | Bias | MAE | SSIM | Oklab ΔE | Zero % |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | :---: | ---: | ---: | ---: | ---: | ---: |
| `portrait_skin_grain` (256×256) | Lossless | 83,022 | 81,557 | 1.8% | 8.24 | 4,380 | inf | 0.00 | 0 | +0/+0 | +0.000 | 0.000 | 1.0000 | 0.0000 | 16.7% |
| `portrait_skin_grain` | Archival | 83,022 | 49,555 | 40.3% | 11.37 | 7,374 | 49.97 | 0.65 | 1 | -1/+1 | -0.003 | 0.654 | 0.9945 | 0.0025 | 45.8% |
| `portrait_skin_grain` | Balanced | 83,022 | 48,998 | 41.0% | 11.02 | 7,414 | 49.95 | 0.66 | 1 | -1/+1 | -0.002 | 0.658 | 0.9945 | 0.0025 | 45.9% |
| `portrait_skin_grain` | Compact | 83,022 | 38,966 | 53.1% | 10.52 | 11,179 | 45.20 | 1.97 | 2 | -2/+2 | -0.012 | 1.181 | 0.9830 | 0.0043 | 66.6% |
| `hair_edges_bokeh` (256×256) | Lossless | 85,628 | 85,550 | 0.1% | 9.18 | 24,326 | inf | 0.00 | 0 | +0/+0 | +0.000 | 0.000 | 1.0000 | 0.0000 | 19.3% |
| `hair_edges_bokeh` | Archival | 85,628 | 82,864 | 3.2% | 8.72 | 27,504 | 51.68 | 0.44 | 1 | -1/+1 | -0.006 | 0.442 | 0.9973 | 0.0018 | 45.5% |
| `hair_edges_bokeh` | Balanced | 85,628 | 80,961 | 5.5% | 8.61 | 27,614 | 51.45 | 0.47 | 1 | -1/+1 | -0.003 | 0.465 | 0.9972 | 0.0019 | 46.9% |
| `hair_edges_bokeh` | Compact | 85,628 | 71,545 | 16.4% | 7.27 | 27,585 | 47.34 | 1.20 | 2 | -2/+2 | -0.069 | 0.757 | 0.9926 | 0.0030 | 61.2% |
| `microtexture_pores` (256×256) | Lossless | 81,165 | 80,672 | 0.6% | 7.19 | 664 | inf | 0.00 | 0 | +0/+0 | +0.000 | 0.000 | 1.0000 | 0.0000 | 12.4% |
| `microtexture_pores` | Archival | 81,165 | 55,894 | 31.1% | 10.68 | 1,924 | 50.07 | 0.64 | 1 | -1/+1 | +0.002 | 0.640 | 0.9958 | 0.0025 | 34.2% |
| `microtexture_pores` | Balanced | 81,165 | 52,782 | 35.0% | 10.82 | 2,106 | 49.90 | 0.66 | 1 | -1/+1 | +0.004 | 0.665 | 0.9957 | 0.0026 | 34.2% |
| `microtexture_pores` | Compact | 81,165 | 43,718 | 46.1% | 10.15 | 3,912 | 45.23 | 1.95 | 2 | -2/+2 | +0.005 | 1.178 | 0.9870 | 0.0043 | 51.4% |
| `alpha_cutout_feather` (256×256) | Lossless | 176,342 | 175,529 | 0.5% | 9.39 | 46,060 | inf | 0.00 | 0 | +0/+0 | +0.000 | 0.000 | 1.0000 | 0.0000 | 28.1% |
| `alpha_cutout_feather` | Archival | 176,342 | 35,584 | 79.8% | 6.64 | 11,624 | 55.54 | 0.18 | 1 | -1/+1 | -0.001 | 0.182 | 0.9978 | 0.0009 | 78.4% |
| `alpha_cutout_feather` | Balanced | 176,342 | 31,129 | 82.3% | 6.81 | 11,773 | 54.54 | 0.23 | 1 | -1/+1 | -0.001 | 0.229 | 0.9974 | 0.0011 | 80.4% |
| `alpha_cutout_feather` | Compact | 176,342 | 27,345 | 84.5% | 6.99 | 13,352 | 50.44 | 0.59 | 2 | -2/+2 | -0.005 | 0.372 | 0.9927 | 0.0018 | 86.4% |
| `grayscale_portrait` (256×256) | Lossless | 33,183 | 33,059 | 0.4% | 2.29 | 170 | inf | 0.00 | 0 | +0/+0 | +0.000 | 0.000 | 1.0000 | 0.0000 | 16.8% |
| `grayscale_portrait` | Archival | 33,183 | 20,018 | 39.7% | 4.90 | 173 | 49.98 | 0.65 | 1 | -1/+1 | +0.002 | 0.653 | 0.9917 | 0.0021 | 45.9% |
| `grayscale_portrait` | Balanced | 33,183 | 19,851 | 40.2% | 4.66 | 173 | 49.96 | 0.66 | 1 | -1/+1 | +0.004 | 0.656 | 0.9917 | 0.0022 | 46.0% |
| `grayscale_portrait` | Compact | 33,183 | 15,125 | 54.4% | 3.96 | 176 | 45.21 | 1.96 | 2 | -2/+2 | -0.008 | 1.177 | 0.9755 | 0.0039 | 66.6% |
| `solid_color` (128×128) | All 4 | 364 | 331 | 9.1% | 0.37–0.48 | 1 | inf | 0.00 | 0 | +0/+0 | +0.000 | 0.000 | 1.0000 | 0.0000 | 100.0% |
| `edge_1x1` | All 4 | 69 | 69 | 0.0% | 0.01 | 1 | inf | 0.00 | 0 | +0/+0 | +0.000 | 0.000 | 1.0000 | 0.0000 | 0.0% |
| `edge_1x64` | All 4 | 93 | 93 / 88 | 0.0% / 5.4% | 0.02 | 64 / 57 | inf | 0.00 | 0 | +0/+0 | +0.000 | 0.000 | 1.0000 | 0.0000 | 28.1–34.4% |
| `edge_64x1` | Lossless–Cmp | 77 | 77–110 | 0.0% to -42.9% | 0.01–0.02 | 64–29 | inf–48.99 | 0.00–0.82 | 0–2 | -2/+2 | -0.055 to +0.055 | 0.000–0.492 | 1.0000–0.9997 | 0.0000–0.0034 | 39.1–61.7% |
| `edge_17x13` | Arch / Bal / Cmp | 418 | 321 / 321 / 295 | 23.2 / 23.2 / 29.4% | 0.04–0.05 | 221 | 50.26 / 50.26 / 45.48 | 0.61–1.84 | 1 / 1 / 2 | -2/+2 | -0.024 to +0.051 | 0.612–1.116 | 0.9992–0.9978 | 0.0024–0.0041 | 15.8–26.4% |

Notes on table metrics:
- On `alpha_cutout_feather`, `compute_metrics` averages across all 4 channels including pinned `alpha == 0` / `255`, inflating PSNR/MSE/MAE relative to visible RGB error alone.
- Under lossy presets, unique color count can increase compared to the original (e.g., `portrait_skin_grain`: `4,380 -> 11,179`) because per-channel lattice rounding populates adjacent truecolor shades around the original values while collapsing the filtered residual alphabet.
- `solid_color` is bit-exact and hits the lossless `Up` row bypass across all lossy presets (`331 B`, `100.0%` zeros, `PSNR = inf`).
- On tiny 1-row inputs such as `edge_64x1`, the default `skip_if_larger = true` returns the original 77-byte PNG unchanged.

### Zone-Split Quality (`VisualMask`: Detail `< 0.7`, Transition `0.7..0.99`, Smooth `>= 0.99`)

Measured by `eval_suite` on the same corpus (`*Ex%` = percentage of channel samples unchanged at error `0`):

| Image | Preset | Det % | Mid % | Sm % | Det MAE | Det Ex% | Mid MAE | Mid Ex% | Sm MAE | Sm Ex% |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `portrait_skin_grain` | Archival | 1.7% | 16.7% | 81.5% | 0.040 | 96.0% | 0.661 | 33.9% | 0.666 | 33.4% |
| `portrait_skin_grain` | Balanced | 1.7% | 16.7% | 81.5% | 0.304 | 69.6% | 0.661 | 33.9% | 0.665 | 33.5% |
| `portrait_skin_grain` | Compact | 1.7% | 16.7% | 81.5% | 0.449 | 62.8% | 1.216 | 19.4% | 1.189 | 20.6% |
| `hair_edges_bokeh` | Archival | 33.7% | 8.6% | 57.8% | 0.010 | 99.0% | 0.662 | 33.8% | 0.660 | 34.0% |
| `hair_edges_bokeh` | Balanced | 33.7% | 8.6% | 57.8% | 0.081 | 91.9% | 0.660 | 34.0% | 0.660 | 34.0% |
| `hair_edges_bokeh` | Compact | 33.7% | 8.6% | 57.8% | 0.121 | 89.4% | 1.157 | 21.9% | 1.068 | 25.2% |
| `microtexture_pores` | Archival | 5.0% | 73.3% | 21.7% | 0.175 | 82.5% | 0.666 | 33.4% | 0.660 | 34.0% |
| `microtexture_pores` | Balanced | 5.0% | 73.3% | 21.7% | 0.648 | 35.2% | 0.667 | 33.3% | 0.660 | 34.0% |
| `microtexture_pores` | Compact | 5.0% | 73.3% | 21.7% | 0.987 | 25.3% | 1.195 | 20.3% | 1.167 | 21.5% |
| `alpha_cutout_feather` | Archival | 12.6% | 5.9% | 81.6% | 0.049 | 95.1% | 0.538 | 46.2% | 0.177 | 82.3% |
| `alpha_cutout_feather` | Balanced | 12.6% | 5.9% | 81.6% | 0.426 | 57.4% | 0.534 | 46.6% | 0.176 | 82.4% |
| `alpha_cutout_feather` | Compact | 12.6% | 5.9% | 81.6% | 0.528 | 55.0% | 0.928 | 36.1% | 0.308 | 79.2% |
| `grayscale_portrait` | Archival | 1.7% | 18.1% | 80.2% | 0.033 | 96.7% | 0.666 | 33.4% | 0.663 | 33.7% |
| `grayscale_portrait` | Balanced | 1.7% | 18.1% | 80.2% | 0.181 | 81.9% | 0.667 | 33.3% | 0.664 | 33.6% |
| `grayscale_portrait` | Compact | 1.7% | 18.1% | 80.2% | 0.289 | 76.1% | 1.216 | 19.2% | 1.187 | 20.7% |

### Large Smooth Gradients (1920×1080)

Measured with `skip_if_larger = false` inside `eval_suite` (`Orig (B)` here is VelvetPNG's own `Lossless` output, so `Lossless` `Saved %` is self-relative `0.0%`; `MaxRowB` = worst per-row mean signed error in LSB; `MaxJ` = worst adjacent-pixel error jump in LSB; `Shift` = least-squares effective subpixel shift `(dx, dy)` in pixels):

| Image | Preset | Orig (B) | Out (B) | Saved % | Time (ms) | PSNR (dB) | MaxE | Bias | MaxRowB | MaxJ | Oklab ΔE | Zero % | Shift (dx, dy) px |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | :---: |
| `sky_gradient_1080p` | Lossless | 9,339 | 9,339 | 0.0% | 49.3 | inf | 0 | +0.000 | +0.000 | 0 | 0.0000 | 100.0% | `(+0.000, -0.000)` |
| `sky_gradient_1080p` | Archival | 9,339 | 9,339 | 0.0% | 25.0 | inf | 0 | +0.000 | +0.000 | 0 | 0.0000 | 100.0% | `(+0.000, -0.000)` |
| `sky_gradient_1080p` | Balanced | 9,339 | 9,339 | 0.0% | 24.0 | inf | 0 | +0.000 | +0.000 | 0 | 0.0000 | 100.0% | `(+0.000, -0.000)` |
| `sky_gradient_1080p` | Compact | 9,339 | 9,339 | 0.0% | 25.7 | inf | 0 | +0.000 | +0.000 | 0 | 0.0000 | 100.0% | `(+0.000, -0.000)` |
| `studio_vignette_1080p` | Lossless | 304,696 | 304,696 | 0.0% | 126.6 | inf | 0 | +0.000 | +0.000 | 0 | 0.0000 | 93.6% | `(-0.000, -0.000)` |
| `studio_vignette_1080p` | Archival | 304,696 | 278,961 | 8.4% | 139.3 | 49.10 | 1 | -0.549 | -0.889 | 2 | 0.0029 | 95.6% | `(+0.205, +0.093)` |
| `studio_vignette_1080p` | Balanced | 304,696 | 279,337 | 8.3% | 132.5 | 49.10 | 1 | -0.549 | -0.885 | 2 | 0.0029 | 95.5% | `(+0.205, +0.091)` |
| `studio_vignette_1080p` | Compact | 304,696 | 225,649 | 25.9% | 122.6 | 43.79 | 2 | -1.093 | -1.757 | 4 | 0.0053 | 97.0% | `(+0.395, +0.283)` |

On pure synthetic 1080p gradients:
- **1D vertical gradients (`sky_gradient_1080p`):** Per-row lossless `Paeth`/`Up` bypass yields exact `9,339 B` (`0.0%` vs `Lossless`, `100.0%` zeros, `PSNR = inf`, zero shift) across all lossy presets in ~24–26 ms.
- **2D radial vignette (`studio_vignette_1080p`):** Zero-deadzone odd lattices cut `Compact` subpixel shift from `(+0.646, +0.601) px` (`v0.4.1`) to `(+0.395, +0.283) px` while improving savings (`23.8% -> 25.9%`, `225,649 B`); `Archival` drops from `(+0.542, +0.475) px` to `(+0.205, +0.093) px` (`278,961 B`, `0.13%` below `Balanced`'s `279,337 B` due to `q_shadow = 1` in dark corners).

*(Note: real-photo multi-megapixel spot-checks run on external local fixtures are omitted from this table because those fixtures are not committed to the repository.)*

## CLI Usage

```bash
# Optimize in place (balanced preset, skips write if output is not smaller)
velvetpng photo.png

# Archival portrait optimization to a specific output file with diagnostics
velvetpng portrait.png -o portrait_opt.png --preset archival --verbose

# Stream PNG from stdin to stdout
velvetpng - --preset balanced < input.png > output.png

# Parallel batch optimization, stripping non-color metadata
velvetpng *.png --preset balanced --strip --jobs 4
```

### Exit Codes

- `0`: All inputs succeeded.
- `1`: Single input failed, all batch inputs failed, or thread-pool initialization failed.
- `2`: Invalid CLI arguments or conflicting flags (e.g., `--preset` + `--quality`, `--skip-if-larger` + `--force`, `--jobs 0`, or `-` in batch mode).
- `4`: Partial batch failure (some inputs succeeded, some failed).

## Library Usage & Cargo Features

`velvetpng` provides three feature configurations:

- **Minimal single-threaded library** (`default-features = false`): zero `rayon` and zero `clap` dependencies.
- **Multi-threaded library without CLI** (`default-features = false, features = ["parallel"]`): enables parallel `VisualMask` strip computation via `rayon` for images with `>= 65,536` pixels.
- **Default (`cli`)**: enables `clap` + `parallel` (plus Unix-only `xattr` and `libc`) for the CLI binary, parallel `VisualMask`, and parallel batch file processing.

```toml
[dependencies]
# Single-threaded library (minimal dependencies):
velvetpng = { version = "0.5", default-features = false }

# Or with parallel VisualMask (no CLI dependencies):
# velvetpng = { version = "0.5", default-features = false, features = ["parallel"] }
```

Example for embedding inside a desktop image viewer with live progress updates:

```rust
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use velvetpng::{
    OptimizationReport, OptimizeConfig, PixelLayout, PreservedChunks, Preset, Error,
    optimize_png_bytes_with_progress, optimize_raw_pixels_sequential,
    optimize_raw_pixels_with_metadata_and_progress,
};

/// Re-optimize an already-encoded PNG buffer (preserves ICC/sRGB/EXIF/tEXt metadata).
pub fn export_optimized_png_from_bytes(
    source_png: &[u8],
    preset: Preset,
    progress_rows: Arc<AtomicU32>,
) -> Result<(Vec<u8>, OptimizationReport), Error> {
    let mut cfg = OptimizeConfig::from_preset(preset);
    cfg.keep_metadata = true;
    cfg.skip_if_larger = true;
    cfg.clear_hidden_alpha = true;

    optimize_png_bytes_with_progress(source_png, &cfg, |done_rows, _total_rows| {
        progress_rows.store(done_rows, Ordering::Relaxed);
    })
}

/// Encode an in-memory RGBA8 canvas directly to an optimized truecolor PNG while preserving
/// validated color profiles (`iCCP`, `cICP`, `mDCV`, `cLLI`, `sRGB`) and metadata chunks.
pub fn export_canvas_rgba8_with_metadata(
    rgba_pixels: &[u8],
    width: u32,
    height: u32,
    quality: u8,
    metadata: &PreservedChunks,
) -> Result<(Vec<u8>, OptimizationReport), Error> {
    let cfg = OptimizeConfig::with_quality(quality);
    optimize_raw_pixels_with_metadata_and_progress(
        rgba_pixels,
        width,
        height,
        PixelLayout::Rgba8,
        &cfg,
        metadata,
        |_done, _total| {},
    )
}

/// Single-threaded raw-pixel variant for outer batch parallelism (no nested Rayon fan-out).
pub fn export_canvas_batch_item(
    rgb_pixels: &[u8],
    width: u32,
    height: u32,
    preset: Preset,
) -> Result<(Vec<u8>, OptimizationReport), Error> {
    let cfg = OptimizeConfig::from_preset(preset);
    optimize_raw_pixels_sequential(rgb_pixels, width, height, PixelLayout::Rgb8, &cfg)
}
```

## Security, Metadata & Known Limitations

- **Safety & hardening**: `#![forbid(unsafe_code)]` at both crate roots; strict PNG chunk CRC-32 validation, RFC 2083 31-bit chunk-length bounds (`2^31 - 1`), ancillary + safe-to-copy bit enforcement (RFC 2083 §3.3), contiguous non-empty `IDAT` stream, empty `IEND` + no trailing bytes, APNG (`acTL`) rejection, bounded CLI input reads (`512 MiB`), symlink refusal on atomic writes, Unix extended attribute preservation (`user.*`, excluding `security.*`/`system.*`/`trusted.*`, via optional `xattr` on `cli` builds) when overwriting existing files in place, strict `--strip` / `keep_metadata = false` enforcement even when `skip_if_larger = true` (falls back to `metadata::strip_non_color_chunks` keeping original `IDAT` untouched instead of leaking unstripped input bytes), independent cumulative retained ancillary metadata cap (`32 MiB`, `DEFAULT_MAX_METADATA_BYTES`) plus `MAX_METADATA_CHUNKS = 16,384` and per-chunk header/struct overhead accounting against zero-length chunk floods, and configurable decode limits (default `16384×16384` max dimensions and `256 MiB` max decoded pixel buffer) against PNG decompression bombs.
- **Alpha & color management**: `alpha == 0` and `alpha == 255` stay strictly pinned; `Preset::Lossless`, `OptimizeConfig::with_quality(0)`, and CLI `--quality 0` preserve hidden RGB channels under `alpha == 0` by default (lossy presets clear them unless `--keep-hidden-alpha` is set); compatible color chunks (`sRGB`, `gAMA`, `cHRM`, `iCCP`, `cICP`, `mDCV`, `cLLI`, plus legacy early-draft lowercase aliases `mDCv`/`cLLi`) are preserved (`iCCP` takes precedence when both `sRGB` and `iCCP` appear), and RGB→Grayscale compaction is skipped when `iCCP`, `cICP`, `mDCV`, or `mDCv` is present so custom tone-response or mastering-display curves are never silently dropped. Callers passing `Gray8`/`GrayAlpha8` inputs to `optimize_raw_pixels_*_with_metadata` are responsible for not supplying RGB-only `cICP`/`mDCV` chunks or RGB ICC profiles. Safe-to-copy ancillary and standard metadata (`tEXt`, `iTXt`, `zTXt`, `eXIf`, `pHYs`, `oFFs`, `tIME`) preserve PNG spec `BeforeIdat` / `AfterIdat` placement when `keep_metadata = true` (with `eXIf`, `mDCV`, `cLLI`, `mDCv`, `cLLi`, `oFFs`, and standard singletons deduplicated).
- **Known limitations**:
  - Caller-supplied `PreservedChunks` passed to `optimize_raw_pixels_*_with_metadata` are validated with the same chunk-count, ASCII chunk-type, RFC 2083 length, and cumulative overhead-charged byte limits as decoded PNG streams (`metadata::validate_preserved_chunks`); direct callers of `encode_png_from_filtered` must also invoke `metadata::filter_chunks_for_output` to enforce exclusion, deduplication, and placement rules. Fixed-length payload internals (e.g., `pHYs`, `sRGB`, `iCCP` zlib bodies) are not inspected.
  - `flate2` + `zlib-rs` (levels `1..=9`) prioritizes interactive encoding speed over exhaustive bit-level repacking in pure `Lossless` mode; heavier offline optimizers can still shave extra bytes on strictly lossless streams.
  - On pure smooth 2D gradients, strictly isotropic `Average` (`(left + up) >> 1`) introduces a small truncation bias (`-0.5` on odd sums), leaving `studio_vignette_1080p` at `Bias -0.549` (`Archival`/`Balanced`, `MaxE 1`, shift `(+0.205, +0.093)`/`(+0.205, +0.091) px`) and `Bias -1.093` (`Compact`, `MaxE 2`, shift `(+0.395, +0.283) px`). On the same vignette, `Archival` (`278,961 B`) is `0.13%` smaller than `Balanced` (`279,337 B`) because `q_shadow = 1` pins the darkest corners while `Balanced` rounds them onto `3Z`.
  - `quality` maps onto three discrete bands (`1..=35`, `36..=65`, `66..=100`): `q = 35 -> 36` switches `q_shadow` (`1 -> 3`) and `shadow_lo`/`shadow_hi` (`45.0..65.0 -> 0.0..0.0`), while `q = 65 -> 66` switches `q_smooth` (`3 -> 5`), `mid_t` (`1.0 -> 0.85`), `shadow_lo`/`shadow_hi` (`0.0..0.0 -> 40.0..72.0`), and `max_err` (`1 -> 2`). `edge_t` remains monotonically non-increasing across `1..=100` (`0.85 -> 0.65 -> 0.36 -> 0.35 -> 0.30 -> 0.25 -> 0.22 -> 0.18`).
  - 16-bit PNGs are explicitly rejected (`Error::UnsupportedBitDepth(16)`).
  - `VelvetLattice` runs a single-pass sequential 2D DPCM loop (holding only one rolling previous row when `keep_recon = false`, plus one `RowBuf`, with zero per-row frequency histograms). Under `parallel`, single-image workloads parallelize `VisualMask` strip computation (`>= 65,536` pixels), while `optimize_png_bytes_sequential`, `optimize_raw_pixels_sequential`, `optimize_raw_pixels_sequential_with_metadata`, and batch CLI workers run strictly single-threaded within each image (no nested Rayon fan-out).

## License

Dual-licensed under either:

- MIT License ([LICENSE-MIT](LICENSE-MIT))
- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))

at your option.
