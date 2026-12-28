# VelvetPNG

Pure-Rust (`#![forbid(unsafe_code)]`) perceptual near-lossless truecolor PNG optimizer for photographs, smooth tonal gradients, and fine microtextures (skin transitions, specular catchlights, eyes, hair strands, eyelashes, pores, subtle grain, and bokeh).

Dual-licensed under `MIT OR Apache-2.0`.

## Overview & Design

`velvetpng` keeps outputs in continuous 8-bit truecolor (`Gray8`, `GrayAlpha8`, `Rgb8`, or `Rgba8`, automatically compacted whenever lossless) without palette quantization, preserving continuous tonal depth across hundreds of thousands of colors.

### Production Engine (`src/engine/velvet_avg.rs` — `VelvetAvg`)

- **Strictly 2D Isotropic Predictor**: Uses PNG `Average` (`(left + up) >> 1`) on every non-bypassed scanline `y >= 1` (`Sub` on row `0`, column `x == 0` pinned exact lossless so flat fills remain bit-exact). Equal `0.5` horizontal and `0.5` vertical error damping avoids directional column-locking streaks.
- **Lossless 1D Row Bypass**: On `y >= 1`, skips lossy quantization and emits exact `Up` when `orig_row == prev_row` (`100%` zero residuals, no redundant row copy). When `orig_row` is horizontally constant (`orig_row[bpp..] == orig_row[..row_bytes - bpp]`), emits exact `Paeth` (column-0 vertical delta + zeros) if `prev_row` is also horizontally constant, or falls back to exact `Sub` (column-0 raw pixel + zeros) when `prev_row` varies horizontally. This keeps 1D vertical gradients, letterbox bars, and flat cutout rows bit-exact (`PSNR = inf`, zero bias) without inflating under `Average`.
- **Degenerate Width Handling**: When `width <= 1`, every pixel has `x == 0`, so `VelvetAvg` delegates directly to lossless adaptive filtering (`Up` on `y >= 1`) instead of `Average` with virtual `a = 0`.
- **Alpha-Aware Perceptual Visual Mask (`src/mask.rs`)**: Computes Sobel gradient magnitude, 4-neighbor Laplacian detail energy, opponent chroma gradients, and alpha-boundary gradients with 3×3 max dilation in bounded horizontal strips (`STRIP_ROWS = 64`) with reusable per-worker row scratch buffers. Applies a single concave curve `ts = t^2` (`t = ((m - 0.15) / 0.85).clamp(0.0, 1.0)`) on top of `VisualMask`'s S-curve (avoiding double-smoothstep flattening across textured mid-zones) so sharp edges, hair, eyelashes, pores, and catchlights stay tightly bounded while smooth bokeh and skin receive stronger compression.
- **Monochrome IGN Micro-Grain Dithering**: Applies deterministic monochrome Interleaved Gradient Noise threshold modulation (strictly monotonic `dither_amp` across `quality = 1..=100`, scaled by `ts`) to break up deadzone contour transitions in smooth regions into fine neutral grain.
- **Symmetric Zero-Centered Deadzone Quantization + Mask-Scaled 2D Feedback**: Quantizes residuals symmetrically around `0` (`|o - pred + noise + eff_sd * e_prev| <= dz -> 0`, larger values snapped continuously to `step.max(1.0)` with no global bias offset). Because `sd_gain` interpolates from `0.0` at `q = 25` to `0.25` at `q = 50`, feedback activates for **`q >= 26`** (`eff_sd = sd_gain * ts^2`, `0.5 * (acc_left + acc_up)` on `y >= 1`, 1D horizontal `acc_left` on `y == 0`, `SD_DECAY = 0.75`, loop DC gain `<= 1.00` in smooth zones and tapering to `0.0` on edges, zero extra allocation when `sd_gain == 0.0`). Inside the `use_sd` path, `max_e_clamp = (max_err - 1e-4).ceil()` bounds worst-case error (`<= 2` through `q = 50`, `<= 3` through `q = 80`, `<= 4` through `q = 100`). Accumulators reset to `0.0` at `x == 0`, transparent pixels, cutout-border RGB, alpha channels, and bypass rows.
- **Chroma-Coupled Smooth-Zone Rounding**: For non-grayscale pixels in smooth/transition zones (`m >= 0.70`, `q >= 26`, `x > 0`, excluding transparent and cutout-border pixels), computes the 3-channel mean residual and shares one quantized RGB residual (sign and magnitude) across `R`, `G`, and `B` whenever their L∞ deviation from the mean stays within `couple_spread = 1.25 * (sd_gain / 0.25).clamp(0.0, 1.0)` (ramps smoothly from `0.0` at `Archival` to `1.25` LSB at `Balanced`–`Max`, up to `2.50` LSB peak-to-peak; note the hard gate at `m == 0.70`). This cuts chromatic speckle on neutral gradients and improves compression while keeping `Archival` fidelity intact and leaving alpha strictly independent.
- **Alpha & Cutout-Boundary Protection**: Strictly pins `alpha == 0`, `alpha == 255`, RGB channels under `alpha == 0`, and non-transparent (`a > 0`) RGB pixels directly adjacent (`left` or `up`) to `alpha == 0` so transparent cutout borders never quantize against zeroed or hidden neighbor RGB values.
- **Compression**: Compacts color layouts losslessly when exact and encodes with `flate2` (`zlib-rs`).

## Presets

| Preset | Quality | Typical `MaxE` (at preset) | Intended Use |
| --- | :---: | :---: | --- |
| `lossless` | `0` | `0` (`PSNR = inf`) | Bit-exact layout compaction, metadata control, optimal adaptive filtering (preserves hidden RGB under `alpha == 0` unless explicitly cleared) |
| `archival` | `25` | `<= 2` (`PSNR ~50 dB` on portraits) | Near-transparent archival photography & portraits (`sd_gain = 0.0`, no feedback/coupling) |
| `balanced` | `50` | `<= 2` (`PSNR ~46–48 dB` on portraits) | Everyday photos and renders (`q_smooth = 4.0`, `dz_smooth = 2.5`, `dither_amp = 0.65`, `sd_gain = 0.25`, loop DC gain `1.00`, `couple_spread = 1.25`) |
| `compact` | `80` | `<= 3` (`PSNR ~44–46.3 dB` on portraits) | Higher compression step above `balanced` (`q_smooth = 5.0`, `dz_smooth = 3.5`, `dither_amp = 0.70`, `sd_gain = 0.25`, loop DC gain `1.00`, `couple_spread = 1.25`) |

*(Note: continuous `quality` values interpolate piecewise-linearly between knots; `q = 100` uses `q_smooth = 6.0`, `dz_smooth = 4.5`, `dither_amp = 0.75`, `sd_gain = 0.25`, `sd_cap = 5.0`, and `MaxE <= 4`.)*

## Benchmark Results

Measured in `--release` via `cargo run --release --example eval_suite` (`skip_if_larger = false` in harness to expose raw engine behavior on tiny/degenerate inputs; `eval_suite` emits 200% zoomed crops and 16× amplified difference maps into `eval_artifacts/final_presets`):

| Image | Preset | Orig (B) | Out (B) | Saved % | Time (ms) | Uniq Colors | PSNR (dB) | MSE | MaxE | Min/Max | Bias | MAE | SSIM | Oklab ΔE | Zero % |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | :---: | ---: | ---: | ---: | ---: | ---: |
| `portrait_skin_grain` (256×256) | Lossless | 83,022 | 81,558 | 1.8% | 8.32 | 4,380 | inf | 0.00 | 0 | +0/+0 | +0.000 | 0.000 | 1.0000 | 0.0000 | 16.7% |
| `portrait_skin_grain` | Archival | 83,022 | 50,965 | 38.6% | 12.32 | 7,298 | 49.98 | 0.65 | 2 | -2/+2 | -0.003 | 0.652 | 0.9945 | 0.0025 | 45.7% |
| `portrait_skin_grain` | Balanced | 83,022 | 38,088 | 54.1% | 10.73 | 6,593 | 46.21 | 1.55 | 2 | -2/+2 | -0.030 | 1.013 | 0.9808 | 0.0036 | 64.7% |
| `portrait_skin_grain` | Compact | 83,022 | 28,774 | 65.3% | 11.72 | 7,809 | 43.93 | 2.63 | 3 | -3/+3 | -0.083 | 1.319 | 0.9672 | 0.0047 | 81.1% |
| `hair_edges_bokeh` (256×256) | Lossless | 85,628 | 85,550 | 0.1% | 9.60 | 24,326 | inf | 0.00 | 0 | +0/+0 | +0.000 | 0.000 | 1.0000 | 0.0000 | 19.3% |
| `hair_edges_bokeh` | Archival | 85,628 | 84,206 | 1.7% | 11.11 | 27,577 | 51.65 | 0.44 | 2 | -2/+2 | -0.002 | 0.444 | 0.9973 | 0.0018 | 44.5% |
| `hair_edges_bokeh` | Balanced | 85,628 | 64,674 | 24.5% | 9.20 | 26,617 | 47.60 | 1.13 | 2 | -2/+2 | -0.052 | 0.811 | 0.9918 | 0.0033 | 56.9% |
| `hair_edges_bokeh` | Compact | 85,628 | 57,107 | 33.3% | 8.29 | 25,046 | 46.27 | 1.54 | 3 | -3/+3 | -0.177 | 0.929 | 0.9898 | 0.0037 | 67.3% |
| `microtexture_pores` (256×256) | Lossless | 81,165 | 80,672 | 0.6% | 7.37 | 664 | inf | 0.00 | 0 | +0/+0 | +0.000 | 0.000 | 1.0000 | 0.0000 | 12.4% |
| `microtexture_pores` | Archival | 81,165 | 68,088 | 16.1% | 11.42 | 1,818 | 50.21 | 0.62 | 2 | -2/+2 | +0.002 | 0.615 | 0.9957 | 0.0024 | 32.2% |
| `microtexture_pores` | Balanced | 81,165 | 46,432 | 42.8% | 10.38 | 1,911 | 46.70 | 1.39 | 2 | -2/+2 | -0.011 | 0.943 | 0.9869 | 0.0034 | 45.9% |
| `microtexture_pores` | Compact | 81,165 | 42,135 | 48.1% | 9.86 | 2,497 | 44.45 | 2.34 | 3 | -3/+3 | -0.023 | 1.225 | 0.9773 | 0.0043 | 58.4% |
| `alpha_cutout_feather` (256×256) | Lossless | 176,342 | 175,529 | 0.5% | 9.63 | 46,060 | inf | 0.00 | 0 | +0/+0 | +0.000 | 0.000 | 1.0000 | 0.0000 | 28.1% |
| `alpha_cutout_feather` | Archival | 176,342 | 36,751 | 79.2% | 7.49 | 11,658 | 55.23 | 0.19 | 2 | -2/+2 | +0.000 | 0.195 | 0.9976 | 0.0010 | 77.6% |
| `alpha_cutout_feather` | Balanced | 176,342 | 26,418 | 85.0% | 6.95 | 10,826 | 51.60 | 0.45 | 2 | -2/+2 | -0.009 | 0.316 | 0.9923 | 0.0015 | 83.5% |
| `alpha_cutout_feather` | Compact | 176,342 | 21,811 | 87.6% | 6.36 | 11,058 | 49.78 | 0.68 | 3 | -3/+3 | -0.031 | 0.386 | 0.9880 | 0.0018 | 89.3% |
| `grayscale_portrait` (256×256) | Lossless | 33,183 | 33,059 | 0.4% | 2.15 | 170 | inf | 0.00 | 0 | +0/+0 | +0.000 | 0.000 | 1.0000 | 0.0000 | 16.8% |
| `grayscale_portrait` | Archival | 33,183 | 20,884 | 37.1% | 5.57 | 173 | 50.00 | 0.65 | 2 | -2/+2 | +0.002 | 0.649 | 0.9917 | 0.0021 | 45.8% |
| `grayscale_portrait` | Balanced | 33,183 | 16,878 | 49.1% | 4.90 | 176 | 46.43 | 1.48 | 2 | -2/+2 | -0.016 | 0.989 | 0.9811 | 0.0033 | 67.0% |
| `grayscale_portrait` | Compact | 33,183 | 13,008 | 60.8% | 4.30 | 175 | 44.05 | 2.56 | 3 | -3/+3 | -0.053 | 1.299 | 0.9674 | 0.0043 | 80.5% |
| `solid_color` (128×128) | All 4 | 364 | 331 | 9.1% | 0.36–0.46 | 1 | inf | 0.00 | 0 | +0/+0 | +0.000 | 0.000 | 1.0000 | 0.0000 | 100.0% |
| `edge_1x1` | All 4 | 69 | 69 | 0.0% | 0.01 | 1 | inf | 0.00 | 0 | +0/+0 | +0.000 | 0.000 | 1.0000 | 0.0000 | 0.0% |
| `edge_1x64` | All 4 | 93 | 93 / 88 | 0.0% / 5.4% | 0.02–0.03 | 64 / 57 | inf | 0.00 | 0 | +0/+0 | +0.000 | 0.000 | 1.0000 | 0.0000 | 28.1–34.4% |
| `edge_64x1` | Lossless–Cmp | 77 | 77–110 | 0.0% to -42.9% | 0.01–0.02 | 64–36 | inf–49.29 | 0.00–0.77 | 0–2 | -2/+1 | -0.438 to +0.055 | 0.000–0.438 | 1.0000–0.9998 | 0.0000–0.0030 | 39.1–56.2% |
| `edge_17x13` | Arch / Bal / Cmp | 418 | 354 / 316 / 315 | 15.3 / 24.4 / 24.6% | 0.05–0.06 | 221–220 | 50.68 / 47.24 / 46.02 | 0.56–1.63 | 1 / 2 / 3 | -3/+3 | -0.207 to +0.077 | 0.557–0.988 | 0.9992–0.9976 | 0.0020–0.0035 | 12.4–26.8% |

Notes on table metrics:
- On `alpha_cutout_feather`, `compute_metrics` averages across all 4 channels including pinned `alpha == 0` / `255`, inflating PSNR/MSE/MAE relative to visible RGB error alone.
- Under lossy presets, unique color count increases compared to the original (e.g., `portrait_skin_grain`: `4,380 -> 7,809`, `microtexture_pores`: `664 -> 2,497`) because monochrome IGN dithering populates nearby truecolor shades (significantly fewer stray chromatic shades than prior uncoupled rounding).
- `solid_color` is bit-exact and hits the lossless `Up` row bypass across all lossy presets (`331 B`, `100.0%` zeros, `PSNR = inf`).
- On tiny 1-row inputs such as `edge_64x1`, the default `skip_if_larger = true` returns the original 77-byte PNG unchanged.

### Zone-Split Quality (`VisualMask`: Detail `< 0.7`, Transition `0.7..0.99`, Smooth `>= 0.99`)

Measured by `eval_suite` on the same corpus (`*Ex%` = percentage of channel samples unchanged at error `0`):

| Image | Preset | Det % | Mid % | Sm % | Det MAE | Det Ex% | Mid MAE | Mid Ex% | Sm MAE | Sm Ex% |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `portrait_skin_grain` | Archival | 1.7% | 16.7% | 81.5% | 0.120 | 88.0% | 0.652 | 35.1% | 0.663 | 33.7% |
| `portrait_skin_grain` | Balanced | 1.7% | 16.7% | 81.5% | 0.535 | 46.8% | 0.973 | 27.7% | 1.032 | 24.9% |
| `portrait_skin_grain` | Compact | 1.7% | 16.7% | 81.5% | 0.551 | 45.3% | 1.487 | 17.9% | 1.300 | 21.0% |
| `hair_edges_bokeh` | Archival | 33.7% | 8.6% | 57.8% | 0.027 | 97.3% | 0.618 | 38.5% | 0.661 | 33.9% |
| `hair_edges_bokeh` | Balanced | 33.7% | 8.6% | 57.8% | 0.511 | 49.1% | 0.944 | 27.9% | 0.966 | 27.5% |
| `hair_edges_bokeh` | Compact | 33.7% | 8.6% | 57.8% | 0.511 | 49.0% | 1.200 | 22.9% | 1.132 | 25.3% |
| `microtexture_pores` | Archival | 5.0% | 73.3% | 21.7% | 0.314 | 68.6% | 0.623 | 38.0% | 0.659 | 34.1% |
| `microtexture_pores` | Balanced | 5.0% | 73.3% | 21.7% | 0.588 | 41.3% | 0.947 | 27.7% | 1.012 | 25.8% |
| `microtexture_pores` | Compact | 5.0% | 73.3% | 21.7% | 0.648 | 37.2% | 1.242 | 22.3% | 1.303 | 21.5% |
| `alpha_cutout_feather` | Archival | 12.6% | 5.9% | 81.6% | 0.173 | 82.7% | 0.492 | 51.0% | 0.177 | 82.3% |
| `alpha_cutout_feather` | Balanced | 12.6% | 5.9% | 81.6% | 0.440 | 56.5% | 0.712 | 43.2% | 0.268 | 80.3% |
| `alpha_cutout_feather` | Compact | 12.6% | 5.9% | 81.6% | 0.456 | 54.8% | 0.982 | 37.6% | 0.333 | 79.1% |
| `grayscale_portrait` | Archival | 1.7% | 18.1% | 80.2% | 0.062 | 93.8% | 0.652 | 35.1% | 0.661 | 33.9% |
| `grayscale_portrait` | Balanced | 1.7% | 18.1% | 80.2% | 0.484 | 51.7% | 0.940 | 27.6% | 1.010 | 24.8% |
| `grayscale_portrait` | Compact | 1.7% | 18.1% | 80.2% | 0.549 | 45.8% | 1.454 | 18.2% | 1.281 | 21.2% |

### Large Smooth Gradients (1920×1080)

Measured with `skip_if_larger = false` inside `eval_suite` (`Orig (B)` here is VelvetPNG's own `Lossless` output, so `Lossless` `Saved %` is self-relative `0.0%`; `MaxRowB` = worst per-row mean signed error in LSB; `MaxJ` = worst adjacent-pixel error jump in LSB; `Shift` = least-squares effective subpixel shift `(dx, dy)` in pixels):

| Image | Preset | Orig (B) | Out (B) | Saved % | Time (ms) | PSNR (dB) | MaxE | Bias | MaxRowB | MaxJ | Oklab ΔE | Zero % | Shift (dx, dy) px |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | :---: |
| `sky_gradient_1080p` | Lossless | 9,339 | 9,339 | 0.0% | 40.5 | inf | 0 | +0.000 | +0.000 | 0 | 0.0000 | 100.0% | `(+0.000, -0.000)` |
| `sky_gradient_1080p` | Archival | 9,339 | 9,339 | 0.0% | 20.0 | inf | 0 | +0.000 | +0.000 | 0 | 0.0000 | 100.0% | `(+0.000, -0.000)` |
| `sky_gradient_1080p` | Balanced | 9,339 | 9,339 | 0.0% | 20.1 | inf | 0 | +0.000 | +0.000 | 0 | 0.0000 | 100.0% | `(+0.000, -0.000)` |
| `sky_gradient_1080p` | Compact | 9,339 | 9,339 | 0.0% | 22.6 | inf | 0 | +0.000 | +0.000 | 0 | 0.0000 | 100.0% | `(+0.000, -0.000)` |
| `studio_vignette_1080p` | Lossless | 304,696 | 304,696 | 0.0% | 119.2 | inf | 0 | +0.000 | +0.000 | 0 | 0.0000 | 93.6% | `(-0.000, -0.000)` |
| `studio_vignette_1080p` | Archival | 304,696 | 279,337 | 8.3% | 148.2 | 49.10 | 1 | -0.549 | -0.885 | 2 | 0.0029 | 95.5% | `(+0.205, +0.091)` |
| `studio_vignette_1080p` | Balanced | 304,696 | 175,157 | 42.5% | 148.3 | 46.96 | 2 | -0.555 | -0.940 | 4 | 0.0033 | 95.8% | `(+0.219, +0.292)` |
| `studio_vignette_1080p` | Compact | 304,696 | 116,236 | 61.9% | 136.3 | 44.13 | 3 | -0.936 | -1.502 | 6 | 0.0049 | 96.8% | `(+0.524, +0.564)` |

On pure synthetic 1080p gradients:
- **1D vertical gradients (`sky_gradient_1080p`):** Per-row lossless `Paeth`/`Up` bypass yields exact `9,339 B` (`0.0%` vs `Lossless`, `100.0%` zeros, `PSNR = inf`, zero shift) across all lossy presets in ~20–23 ms.
- **2D radial vignette (`studio_vignette_1080p`):** Chroma-coupled rounding + single `t^2` curve + mask-scaled 2D feedback slashes `Balanced` from `271 KB` (`10.9%`) to **`175 KB` (`42.5%`)** and `Compact` from `225 KB` (`26.2%`) to **`116 KB` (`61.9%`, `PSNR +0.35 dB`)**, while keeping `Balanced` shift tight at `(+0.219, +0.292) px`. Trade-offs: `Balanced` `PSNR` shifts from `48.42` to `46.96 dB` (`-1.46 dB`, `Bias -0.441 -> -0.555`, `MaxRowB -0.782 -> -0.940`); `Compact` shift rises from `(+0.407, +0.299)` to `(+0.524, +0.564) px` (`+29%` on X, `+89%` on Y) and `MaxJ` rises from `5` to `6`.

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
velvetpng = { version = "0.3", default-features = false }

# Or with parallel VisualMask (no CLI dependencies):
# velvetpng = { version = "0.3", default-features = false, features = ["parallel"] }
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
  - PNG `Average` floor rounding `(a + b) >> 1` combined with deadzone stalling still produces residual negative bias and subpixel shift on smooth rising slopes: `Archival` keeps `sd_gain = 0.0` (`studio_vignette_1080p` `MaxRowB -0.885` LSB, `Shift (+0.205, +0.091) px`), `Balanced` (`sd_gain = 0.25`, loop DC gain `1.00`, mask-scaled by `ts^2`) shows `MaxRowB -0.940` LSB and `Shift (+0.219, +0.292) px`, and `Compact` (`sd_gain = 0.25`, loop DC gain `1.00`) shows `MaxRowB -1.502` LSB and `Shift (+0.524, +0.564) px`.
  - When RGB channel residuals differ by more than `couple_spread` (`1.25` LSB at `Balanced`–`Max`), channels are still quantized independently, so strongly chromatic gradients with opposite slopes across channels can develop small directional chroma offsets.
  - Under strong contrast stretching (e.g., 6× local stretch), chroma-coupled quantization can group low-spread gradient grain into slightly larger 2–3 px monochrome clusters compared to uncoupled per-channel noise.
  - Hard-threshold deadzone quantization with non-zero minimum step `k >= 1` creates a jump from `0` to `±step` at `|x| = dz`. The discrete preset knots (`Balanced`, `Compact`, `Max`) sit clear of integer residual boundaries, though intermediate `quality` values (`q = 10..=18`, `31..=45`, `56..=75`, `83..=97`) still straddle integers under `±0.5 * dither_amp`. In addition, `max_e_clamp = (max_err - 1e-4).ceil()` produces 1-LSB clamp transitions at `q = 50 -> 51` (`2 -> 3`) and `q = 80 -> 81` (`3 -> 4`).
  - 16-bit PNGs are explicitly rejected (`Error::UnsupportedBitDepth(16)`).
  - `VelvetAvg` is a single-pass sequential 2D DPCM loop (holding only one rolling previous row when `keep_recon = false`, plus two rolling `f32` error-accumulator rows when `sd_gain > 0.0`, i.e., `q >= 26`). Under `parallel`, single-image workloads parallelize `VisualMask` strip computation (`>= 65,536` pixels), while `optimize_png_bytes_sequential`, `optimize_raw_pixels_sequential`, `optimize_raw_pixels_sequential_with_metadata`, and batch CLI workers run strictly single-threaded within each image (no nested Rayon fan-out).

## License

Dual-licensed under either:

- MIT License ([LICENSE-MIT](LICENSE-MIT))
- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))

at your option.
