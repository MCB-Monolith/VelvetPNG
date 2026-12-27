# VelvetPNG

Pure-Rust (`#![forbid(unsafe_code)]`) perceptual near-lossless truecolor PNG optimizer for photographs, smooth tonal gradients, and fine microtextures (skin transitions, specular catchlights, eyes, hair strands, eyelashes, pores, subtle grain, and bokeh).

Dual-licensed under `MIT OR Apache-2.0`.

## Overview & Design

`velvetpng` keeps outputs in continuous 8-bit truecolor (`Gray8`, `GrayAlpha8`, `Rgb8`, or `Rgba8`, automatically compacted whenever lossless) without palette quantization, preserving continuous tonal depth across hundreds of thousands of colors.

### Production Engine (`src/engine/velvet_avg.rs` — `VelvetAvg`)

- **Strictly 2D Isotropic Predictor**: Uses PNG `Average` (`(left + up) >> 1`) on every non-bypassed scanline `y >= 1` (`Sub` on row `0`, column `x == 0` pinned exact lossless so flat fills remain bit-exact). Equal `0.5` horizontal and `0.5` vertical error damping avoids directional column-locking streaks.
- **Lossless 1D Row Bypass**: On `y >= 1`, skips lossy quantization and emits exact `Up` when `orig_row == prev_row` (`100%` zero residuals, no redundant row copy). When `orig_row` is horizontally constant (`orig_row[bpp..] == orig_row[..row_bytes - bpp]`), emits exact `Paeth` (column-0 vertical delta + zeros) if `prev_row` is also horizontally constant, or falls back to exact `Sub` (column-0 raw pixel + zeros) when `prev_row` varies horizontally. This keeps 1D vertical gradients, letterbox bars, and flat cutout rows bit-exact (`PSNR = inf`, zero bias) without inflating under `Average`.
- **Degenerate Width Handling**: When `width <= 1`, every pixel has `x == 0`, so `VelvetAvg` delegates directly to lossless adaptive filtering (`Up` on `y >= 1`) instead of `Average` with virtual `a = 0`.
- **Alpha-Aware Perceptual Visual Mask (`src/mask.rs`)**: Computes Sobel gradient magnitude, 4-neighbor Laplacian detail energy, opponent chroma gradients, and alpha-boundary gradients with 3×3 max dilation in bounded horizontal strips (`STRIP_ROWS = 64`) with reusable per-worker row scratch buffers. Smoothly maps tolerance scale in `[0.15, 1.0]` via smoothstep to per-pixel quantization step `q(x, y)` and deadzone `dz(x, y)` so sharp edges, hair, eyelashes, pores, and catchlights stay tightly bounded while smooth bokeh and skin receive stronger compression.
- **Monochrome IGN Micro-Grain Dithering**: Applies deterministic monochrome Interleaved Gradient Noise threshold modulation (strictly monotonic `dither_amp` across `quality = 1..=100`, scaled by the smooth mask factor) to break up deadzone contour transitions in smooth regions into fine neutral grain.
- **Symmetric Zero-Centered Deadzone Quantization + Monotonic 2D Leaky Feedback**: Quantizes residuals symmetrically around `0` (`|o - pred + noise + sd_gain * e_prev| <= dz -> 0`, larger values snapped continuously to `step.max(1.0)` with no global bias offset). Because `sd_gain` interpolates from `0.0` at `q = 25` to `0.20` at `q = 50`, feedback activates for **`q >= 26`** (`0.5 * (acc_left + acc_up)` on `y >= 1`, 1D horizontal `acc_left` on `y == 0`, `SD_DECAY = 0.75`, saturated to `±sd_cap`, zero extra allocation when `sd_gain == 0.0`). Inside the `use_sd` path, `max_e_clamp = (max_err - 1e-4).ceil()` bounds worst-case error (`<= 2` through `q = 50`, `<= 3` through `q = 80`, `<= 4` through `q = 100`). Accumulators reset to `0.0` at `x == 0`, transparent pixels, cutout-border RGB, alpha channels, and bypass rows.
- **Alpha & Cutout-Boundary Protection**: Strictly pins `alpha == 0`, `alpha == 255`, RGB channels under `alpha == 0`, and non-transparent (`a > 0`) RGB pixels directly adjacent (`left` or `up`) to `alpha == 0` so transparent cutout borders never quantize against zeroed or hidden neighbor RGB values.
- **Compression**: Compacts color layouts losslessly when exact and encodes with `flate2` (`zlib-rs`).

## Presets

| Preset | Quality | Typical `MaxE` (at preset) | Intended Use |
| --- | :---: | :---: | --- |
| `lossless` | `0` | `0` (`PSNR = inf`) | Bit-exact layout compaction, metadata control, optimal adaptive filtering (preserves hidden RGB under `alpha == 0` unless explicitly cleared) |
| `archival` | `25` | `<= 2` (`PSNR ~50 dB` on portraits) | Near-transparent archival photography & portraits (`sd_gain = 0.0`, no feedback allocation) |
| `balanced` | `50` | `<= 2` (`PSNR ~46–48 dB` on portraits) | Everyday photos and renders (`q_smooth = 4.0`, `dz_smooth = 2.5`, `dither_amp = 0.65`, `sd_gain = 0.20`, loop DC gain `0.80`) |
| `compact` | `80` | `<= 3` (`PSNR ~44–46.4 dB` on portraits) | Higher compression step above `balanced` (`q_smooth = 5.0`, `dz_smooth = 3.5`, `dither_amp = 0.70`, `sd_gain = 0.25`, loop DC gain `1.00`) |

*(Note: continuous `quality` values interpolate piecewise-linearly between knots; `q = 100` uses `q_smooth = 6.0`, `dz_smooth = 4.5`, `dither_amp = 0.75`, `sd_gain = 0.25`, `sd_cap = 5.0`, and `MaxE <= 4`.)*

## Benchmark Results

Measured in `--release` via `cargo run --release --example eval_suite` (`skip_if_larger = false` in harness to expose raw engine behavior on tiny/degenerate inputs; `eval_suite` emits 200% zoomed crops and 16× amplified difference maps into `eval_artifacts/final_presets`):

| Image | Preset | Orig (B) | Out (B) | Saved % | Time (ms) | Uniq Colors | PSNR (dB) | MSE | MaxE | Min/Max | Bias | MAE | SSIM | Oklab ΔE | Zero % |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | :---: | ---: | ---: | ---: | ---: | ---: |
| `portrait_skin_grain` (256×256) | Lossless | 83,022 | 81,558 | 1.8% | 8.10 | 4,380 | inf | 0.00 | 0 | +0/+0 | +0.000 | 0.000 | 1.0000 | 0.0000 | 16.7% |
| `portrait_skin_grain` | Archival | 83,022 | 49,712 | 40.1% | 12.36 | 7,411 | 49.96 | 0.66 | 2 | -2/+2 | -0.003 | 0.656 | 0.9945 | 0.0025 | 45.8% |
| `portrait_skin_grain` | Balanced | 83,022 | 41,758 | 49.7% | 10.60 | 9,212 | 46.40 | 1.49 | 2 | -2/+2 | -0.028 | 0.993 | 0.9856 | 0.0037 | 68.1% |
| `portrait_skin_grain` | Compact | 83,022 | 31,976 | 61.5% | 8.63 | 10,519 | 43.97 | 2.61 | 3 | -3/+3 | -0.079 | 1.313 | 0.9723 | 0.0048 | 82.2% |
| `hair_edges_bokeh` (256×256) | Lossless | 85,628 | 85,550 | 0.1% | 9.20 | 24,326 | inf | 0.00 | 0 | +0/+0 | +0.000 | 0.000 | 1.0000 | 0.0000 | 19.3% |
| `hair_edges_bokeh` | Archival | 85,628 | 82,997 | 3.1% | 10.25 | 27,699 | 51.54 | 0.46 | 2 | -2/+2 | -0.003 | 0.455 | 0.9972 | 0.0019 | 45.2% |
| `hair_edges_bokeh` | Balanced | 85,628 | 66,605 | 22.2% | 9.04 | 27,596 | 47.70 | 1.10 | 2 | -2/+2 | -0.057 | 0.802 | 0.9934 | 0.0033 | 59.3% |
| `hair_edges_bokeh` | Compact | 85,628 | 60,595 | 29.2% | 8.21 | 26,158 | 46.36 | 1.50 | 3 | -3/+3 | -0.140 | 0.924 | 0.9912 | 0.0038 | 66.1% |
| `microtexture_pores` (256×256) | Lossless | 81,165 | 80,672 | 0.6% | 7.05 | 664 | inf | 0.00 | 0 | +0/+0 | +0.000 | 0.000 | 1.0000 | 0.0000 | 12.4% |
| `microtexture_pores` | Archival | 81,165 | 59,616 | 26.5% | 11.46 | 1,968 | 49.98 | 0.65 | 2 | -2/+2 | -0.000 | 0.650 | 0.9957 | 0.0025 | 34.3% |
| `microtexture_pores` | Balanced | 81,165 | 54,698 | 32.6% | 11.33 | 3,072 | 46.52 | 1.45 | 2 | -2/+2 | -0.019 | 0.975 | 0.9898 | 0.0037 | 50.2% |
| `microtexture_pores` | Compact | 81,165 | 50,580 | 37.7% | 10.40 | 4,098 | 44.04 | 2.56 | 3 | -3/+3 | -0.014 | 1.297 | 0.9805 | 0.0048 | 61.4% |
| `alpha_cutout_feather` (256×256) | Lossless | 176,342 | 175,529 | 0.5% | 9.36 | 46,060 | inf | 0.00 | 0 | +0/+0 | +0.000 | 0.000 | 1.0000 | 0.0000 | 28.1% |
| `alpha_cutout_feather` | Archival | 176,342 | 35,381 | 79.9% | 7.22 | 11,717 | 54.89 | 0.21 | 2 | -2/+2 | -0.000 | 0.211 | 0.9974 | 0.0010 | 78.2% |
| `alpha_cutout_feather` | Balanced | 176,342 | 29,514 | 83.3% | 6.98 | 12,536 | 51.58 | 0.45 | 2 | -2/+2 | -0.011 | 0.321 | 0.9939 | 0.0016 | 85.6% |
| `alpha_cutout_feather` | Compact | 176,342 | 24,140 | 86.3% | 6.34 | 12,735 | 49.64 | 0.71 | 3 | -3/+3 | -0.034 | 0.398 | 0.9897 | 0.0019 | 90.1% |
| `grayscale_portrait` (256×256) | Lossless | 33,183 | 33,059 | 0.4% | 1.99 | 170 | inf | 0.00 | 0 | +0/+0 | +0.000 | 0.000 | 1.0000 | 0.0000 | 16.8% |
| `grayscale_portrait` | Archival | 33,183 | 20,034 | 39.6% | 5.68 | 173 | 49.97 | 0.66 | 2 | -2/+2 | +0.000 | 0.655 | 0.9917 | 0.0022 | 46.0% |
| `grayscale_portrait` | Balanced | 33,183 | 16,236 | 51.1% | 5.06 | 176 | 46.40 | 1.49 | 2 | -2/+2 | -0.021 | 0.993 | 0.9810 | 0.0033 | 67.5% |
| `grayscale_portrait` | Compact | 33,183 | 12,480 | 62.4% | 3.97 | 178 | 44.00 | 2.59 | 3 | -3/+3 | -0.054 | 1.308 | 0.9671 | 0.0043 | 80.8% |
| `solid_color` (128×128) | All 4 | 364 | 331 | 9.1% | 0.42–0.44 | 1 | inf | 0.00 | 0 | +0/+0 | +0.000 | 0.000 | 1.0000 | 0.0000 | 100.0% |
| `edge_1x1` | All 4 | 69 | 69 | 0.0% | 0.01 | 1 | inf | 0.00 | 0 | +0/+0 | +0.000 | 0.000 | 1.0000 | 0.0000 | 0.0% |
| `edge_1x64` | All 4 | 93 | 93 / 88 | 0.0% / 5.4% | 0.02–0.04 | 64 / 57 | inf | 0.00 | 0 | +0/+0 | +0.000 | 0.000 | 1.0000 | 0.0000 | 28.1–34.4% |
| `edge_64x1` | Lossless–Cmp | 77 | 77–111 | 0.0% to -44.2% | 0.01–0.02 | 64–29 | inf–48.71 | 0.00–0.88 | 0–2 | -2/+2 | -0.438 to +0.055 | 0.000–0.438 | 1.0000–0.9997 | 0.0000–0.0030 | 39.1–61.7% |
| `edge_17x13` | Arch / Bal / Cmp | 418 | 322 / 303 / 313 | 23.0 / 27.5 / 25.1% | 0.05 | 221–220 | 50.33 / 46.82 / 44.96 | 0.60–2.08 | 2 / 2 / 3 | -3/+3 | -0.246 to +0.042 | 0.600–1.127 | 0.9993–0.9975 | 0.0023–0.0044 | 15.2–34.2% |

Notes on table metrics:
- On `alpha_cutout_feather`, `compute_metrics` averages across all 4 channels including pinned `alpha == 0` / `255`, inflating PSNR/MSE/MAE relative to visible RGB error alone.
- Under lossy presets, unique color count increases compared to the original (e.g., `portrait_skin_grain`: `4,380 -> 10,519`, `microtexture_pores`: `664 -> 4,098`) because monochrome IGN dithering and independent per-channel rounding populate nearby truecolor shades.
- `solid_color` is bit-exact and hits the lossless `Up` row bypass across all lossy presets (`331 B`, `100.0%` zeros, `PSNR = inf`).
- On tiny 1-row inputs such as `edge_64x1`, the default `skip_if_larger = true` returns the original 77-byte PNG unchanged. On tiny 17×13 noise (`edge_17x13`), `Compact` (`313 B`) still slightly exceeds `Balanced` (`303 B`) due to DEFLATE framing variance on 221 pixels.
- Trade-off vs the prior feedback-free `VelvetAvg`: 2D leaky feedback deliberately trades compression ratio and slight encoding time to suppress rising-slope deadzone bias and subpixel shift (e.g., `Balanced` `portrait_skin_grain`: `39,117 -> 41,758 B`, `Bias -0.052 -> -0.028`; `hair_edges_bokeh`: `62,564 -> 66,605 B`, `Bias -0.107 -> -0.057`; `Compact` `microtexture_pores`: `48,606 -> 50,580 B`, `PSNR 45.01 -> 44.04 dB`, `Bias -0.052 -> -0.014`).

### Zone-Split Quality (`VisualMask`: Detail `< 0.7`, Transition `0.7..0.99`, Smooth `>= 0.99`)

Measured by `eval_suite` on the same corpus (`*Ex%` = percentage of channel samples unchanged at error `0`):

| Image | Preset | Det % | Mid % | Sm % | Det MAE | Det Ex% | Mid MAE | Mid Ex% | Sm MAE | Sm Ex% |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `portrait_skin_grain` | Archival | 1.7% | 16.7% | 81.5% | 0.200 | 80.0% | 0.659 | 34.2% | 0.665 | 33.5% |
| `portrait_skin_grain` | Balanced | 1.7% | 16.7% | 81.5% | 0.594 | 42.3% | 0.976 | 26.8% | 1.005 | 24.9% |
| `portrait_skin_grain` | Compact | 1.7% | 16.7% | 81.5% | 0.647 | 41.8% | 1.527 | 17.4% | 1.284 | 21.0% |
| `hair_edges_bokeh` | Archival | 33.7% | 8.6% | 57.8% | 0.050 | 95.0% | 0.661 | 34.1% | 0.661 | 33.9% |
| `hair_edges_bokeh` | Balanced | 33.7% | 8.6% | 57.8% | 0.519 | 48.4% | 0.971 | 26.5% | 0.942 | 28.2% |
| `hair_edges_bokeh` | Compact | 33.7% | 8.6% | 57.8% | 0.534 | 47.9% | 1.249 | 21.7% | 1.103 | 25.8% |
| `microtexture_pores` | Archival | 5.0% | 73.3% | 21.7% | 0.476 | 52.4% | 0.660 | 34.2% | 0.658 | 34.2% |
| `microtexture_pores` | Balanced | 5.0% | 73.3% | 21.7% | 0.722 | 34.8% | 0.990 | 25.4% | 0.982 | 26.4% |
| `microtexture_pores` | Compact | 5.0% | 73.3% | 21.7% | 0.872 | 29.9% | 1.330 | 20.4% | 1.286 | 21.5% |
| `alpha_cutout_feather` | Archival | 12.6% | 5.9% | 81.6% | 0.281 | 71.9% | 0.532 | 46.9% | 0.177 | 82.3% |
| `alpha_cutout_feather` | Balanced | 12.6% | 5.9% | 81.6% | 0.487 | 53.0% | 0.753 | 41.4% | 0.264 | 80.2% |
| `alpha_cutout_feather` | Compact | 12.6% | 5.9% | 81.6% | 0.557 | 50.7% | 1.052 | 35.8% | 0.326 | 79.3% |
| `grayscale_portrait` | Archival | 1.7% | 18.1% | 80.2% | 0.117 | 88.3% | 0.667 | 33.4% | 0.664 | 33.6% |
| `grayscale_portrait` | Balanced | 1.7% | 18.1% | 80.2% | 0.561 | 45.1% | 0.974 | 26.6% | 1.006 | 24.9% |
| `grayscale_portrait` | Compact | 1.7% | 18.1% | 80.2% | 0.586 | 45.0% | 1.480 | 18.8% | 1.285 | 20.9% |

### Large Smooth Gradients (1920×1080)

Measured with `skip_if_larger = false` inside `eval_suite` (`Orig (B)` here is VelvetPNG's own `Lossless` output, so `Lossless` `Saved %` is self-relative `0.0%`; `MaxRowB` = worst per-row mean signed error in LSB; `MaxJ` = worst adjacent-pixel error jump in LSB; `Shift` = least-squares effective subpixel shift `(dx, dy)` in pixels):

| Image | Preset | Orig (B) | Out (B) | Saved % | Time (ms) | PSNR (dB) | MaxE | Bias | MaxRowB | MaxJ | Oklab ΔE | Zero % | Shift (dx, dy) px |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | :---: |
| `sky_gradient_1080p` | Lossless | 9,339 | 9,339 | 0.0% | 40.6 | inf | 0 | +0.000 | +0.000 | 0 | 0.0000 | 100.0% | `(+0.000, -0.000)` |
| `sky_gradient_1080p` | Archival | 9,339 | 9,339 | 0.0% | 20.6 | inf | 0 | +0.000 | +0.000 | 0 | 0.0000 | 100.0% | `(+0.000, -0.000)` |
| `sky_gradient_1080p` | Balanced | 9,339 | 9,339 | 0.0% | 21.1 | inf | 0 | +0.000 | +0.000 | 0 | 0.0000 | 100.0% | `(+0.000, -0.000)` |
| `sky_gradient_1080p` | Compact | 9,339 | 9,339 | 0.0% | 20.9 | inf | 0 | +0.000 | +0.000 | 0 | 0.0000 | 100.0% | `(+0.000, -0.000)` |
| `studio_vignette_1080p` | Lossless | 304,696 | 304,696 | 0.0% | 119.2 | inf | 0 | +0.000 | +0.000 | 0 | 0.0000 | 93.6% | `(-0.000, -0.000)` |
| `studio_vignette_1080p` | Archival | 304,696 | 279,337 | 8.3% | 145.7 | 49.10 | 1 | -0.549 | -0.885 | 2 | 0.0029 | 95.5% | `(+0.205, +0.091)` |
| `studio_vignette_1080p` | Balanced | 304,696 | 271,480 | 10.9% | 154.4 | 48.42 | 2 | -0.441 | -0.782 | 4 | 0.0031 | 96.6% | `(+0.258, +0.274)` |
| `studio_vignette_1080p` | Compact | 304,696 | 224,892 | 26.2% | 143.5 | 43.78 | 3 | -1.098 | -1.758 | 5 | 0.0053 | 97.1% | `(+0.407, +0.299)` |

On pure synthetic 1080p gradients:
- **1D vertical gradients (`sky_gradient_1080p`):** Per-row lossless `Paeth`/`Up` bypass yields exact `9,339 B` (`0.0%` vs `Lossless`, `100.0%` zeros, `PSNR = inf`, zero shift) across all lossy presets in ~21 ms.
- **2D radial vignette (`studio_vignette_1080p`):** Moving `Compact` to `q_smooth = 5.0`, `dz_smooth = 3.5`, `dither_amp = 0.70`, `sd_gain = 0.25` clears the integer-3 resonance trap and restores monotonic preset progression (`279 KB -> 271 KB -> 225 KB`, `8.3% -> 10.9% -> 26.2%`). On `Balanced`, sub-unity-gain 2D feedback (`sd_gain = 0.20`, loop DC gain `0.80`) lifts PSNR from `43.73` to `48.42 dB`, cuts `MaxRowB` from `-1.826` to `-0.782` LSB, and yields `Shift (+0.258, +0.274) px` (still slightly above `Archival`'s `(+0.205, +0.091) px`), at the cost of reduced vignette savings (`23.8% -> 10.9%`), ~23% longer encoding time (`125.5 -> 154.4 ms`), and wider worst adjacent-pixel jump (`MaxJ 3 -> 4` on `Balanced`, `4 -> 5` on `Compact`).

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
velvetpng = { version = "0.2", default-features = false }

# Or with parallel VisualMask (no CLI dependencies):
# velvetpng = { version = "0.2", default-features = false, features = ["parallel"] }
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
  - PNG `Average` floor rounding `(a + b) >> 1` combined with deadzone stalling still produces residual negative bias and subpixel shift on smooth rising slopes: `Archival` keeps `sd_gain = 0.0` (`studio_vignette_1080p` `MaxRowB -0.885` LSB, `Shift (+0.205, +0.091) px`), `Balanced` (`sd_gain = 0.20`, loop DC gain `0.80`) shows `MaxRowB -0.782` LSB and `Shift (+0.258, +0.274) px`, and `Compact` (`sd_gain = 0.25`, loop DC gain `1.00`) shows `MaxRowB -1.758` LSB and `Shift (+0.407, +0.299) px`.
  - Because `R`, `G`, and `B` are quantized independently, synthetic gradients with opposite slopes across channels can develop small directional chroma offsets.
  - Hard-threshold deadzone quantization with non-zero minimum step `k >= 1` creates a jump from `0` to `±step` at `|x| = dz`. The discrete preset knots (`Balanced`, `Compact`, `Max`) sit clear of integer residual boundaries, though intermediate `quality` values (`q = 10..=18`, `31..=45`, `56..=75`, `83..=97`) still straddle integers under `±0.5 * dither_amp`. In addition, `max_e_clamp = (max_err - 1e-4).ceil()` produces 1-LSB clamp transitions at `q = 50 -> 51` (`2 -> 3`) and `q = 80 -> 81` (`3 -> 4`).
  - 16-bit PNGs are explicitly rejected (`Error::UnsupportedBitDepth(16)`).
  - `VelvetAvg` is a single-pass sequential 2D DPCM loop (holding only one rolling previous row when `keep_recon = false`, plus two rolling `f32` error-accumulator rows when `sd_gain > 0.0`, i.e., `q >= 26`). Under `parallel`, single-image workloads parallelize `VisualMask` strip computation (`>= 65,536` pixels), while `optimize_png_bytes_sequential`, `optimize_raw_pixels_sequential`, `optimize_raw_pixels_sequential_with_metadata`, and batch CLI workers run strictly single-threaded within each image (no nested Rayon fan-out).

## License

Dual-licensed under either:

- MIT License ([LICENSE-MIT](LICENSE-MIT))
- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))

at your option.
