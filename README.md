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
- **120°-Phase-Separated IGN Micro-Grain Dithering**: Applies deterministic per-channel Interleaved Gradient Noise (`+0`, `+1/3`, `+2/3` on the outer fractional phase for R, G, and B; pairwise correlation `-1/3`, zero simultaneous peaks `> 0.33`) scaled by `ts` and faded linearly across `luma = 0..45` to break up deadzone contour transitions in smooth regions without firing all three RGB channels in lockstep on the same dark pixel.
- **Weber-Aware Shadow Protection**: Gently scales quantization step `q` and deadzone `dz` down in dark shadows (`0.60 + 0.40 * (luma / 55).clamp(0, 1)`) so isolated quantized steps do not pop as high-contrast dots against deep shadows.
- **Symmetric Zero-Centered Deadzone Quantization + Mask-Scaled 2D Feedback**: Quantizes residuals symmetrically around `0` (`|o - pred + noise + eff_sd * e_prev| <= dz -> 0`, larger values snapped continuously to `step.max(1.0)` with no global bias offset). Because `sd_gain` interpolates from `0.0` at `q = 25` to `0.25` at `q = 50`, feedback activates for **`q >= 26`** (`eff_sd = sd_gain * ts^2`, `0.5 * (acc_left + acc_up)` on `y >= 1`, 1D horizontal `acc_left` on `y == 0`, `SD_DECAY = 0.75`, loop DC gain `<= 1.00` in smooth zones and tapering to `0.0` on edges, zero extra allocation when `sd_gain == 0.0`). Inside the `use_sd` path, `max_e_clamp = (max_err - 1e-4).ceil()` bounds worst-case error (`<= 2` through `q = 50`, `<= 3` through `q = 80`, `<= 4` through `q = 100`). Accumulators reset to `0.0` at `x == 0`, transparent pixels, cutout-border RGB, alpha channels, and bypass rows.
- **Smooth Chroma-Coupled Rounding**: For 3/4-channel pixels (`bpp >= 3`, `q >= 26`, `x > 0`, excluding transparent and cutout-border pixels), smoothly ramps the residual-space spread tolerance across both luminance (`(luma - 50) / 40`) and mask (`(m - 0.70) / 0.25`), sharing one quantized RGB residual `quantize_deadzone(avg, q, dz)` (sign and magnitude) across `R`, `G`, and `B` whenever their residual-space L∞ deviation from the mean stays within `local_couple` (up to `1.25` LSB at `Balanced`–`Max`, `0.0` at `Archival` and in deep shadows `Y <= 50`). Cuts chromatic speckle in bright/mid smooth gradients without introducing white-dot luminance spikes in deep shadows, and leaves alpha strictly independent (using un-Weber-scaled base parameters).
- **Alpha & Cutout-Boundary Protection**: Strictly pins `alpha == 0`, `alpha == 255`, RGB channels under `alpha == 0`, and non-transparent (`a > 0`) RGB pixels directly adjacent (`left` or `up`) to `alpha == 0` so transparent cutout borders never quantize against zeroed or hidden neighbor RGB values.
- **Compression**: Compacts color layouts losslessly when exact and encodes with `flate2` (`zlib-rs`).

## Presets

| Preset | Quality | Typical `MaxE` (at preset) | Intended Use |
| --- | :---: | :---: | --- |
| `lossless` | `0` | `0` (`PSNR = inf`) | Bit-exact layout compaction, metadata control, optimal adaptive filtering (preserves hidden RGB under `alpha == 0` unless explicitly cleared) |
| `archival` | `25` | `<= 2` (`PSNR ~50 dB` on portraits) | Near-transparent archival photography & portraits (`sd_gain = 0.0`, no feedback/coupling) |
| `balanced` | `50` | `<= 2` (`PSNR ~46–48 dB` on portraits) | Everyday photos and renders (`q_smooth = 4.0`, `dz_smooth = 2.5`, `dither_amp = 0.65`, `sd_gain = 0.25`, loop DC gain `1.00`, `couple_spread = 1.25`) |
| `compact` | `80` | `<= 3` (`PSNR ~45.0–47.1 dB` on portraits) | Higher compression step above `balanced` (`q_smooth = 4.0`, `dz_smooth = 3.0`, `dither_amp = 0.70`, `sd_gain = 0.25`, loop DC gain `1.00`, `couple_spread = 1.25`) |

*(Note: continuous `quality` values interpolate piecewise-linearly between knots; `q = 100` uses `q_smooth = 6.0`, `dz_smooth = 4.5`, `dither_amp = 0.75`, `sd_gain = 0.25`, `sd_cap = 5.0`, and `MaxE <= 4`.)*

## Benchmark Results

Measured in `--release` via `cargo run --release --example eval_suite` (`skip_if_larger = false` in harness to expose raw engine behavior on tiny/degenerate inputs; `eval_suite` emits 200% zoomed crops and 16× amplified difference maps into `eval_artifacts/final_presets`):

| Image | Preset | Orig (B) | Out (B) | Saved % | Time (ms) | Uniq Colors | PSNR (dB) | MSE | MaxE | Min/Max | Bias | MAE | SSIM | Oklab ΔE | Zero % |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | :---: | ---: | ---: | ---: | ---: | ---: |
| `portrait_skin_grain` (256×256) | Lossless | 83,022 | 81,557 | 1.8% | 8.26 | 4,380 | inf | 0.00 | 0 | +0/+0 | +0.000 | 0.000 | 1.0000 | 0.0000 | 16.7% |
| `portrait_skin_grain` | Archival | 83,022 | 51,286 | 38.2% | 13.96 | 7,376 | 49.98 | 0.65 | 2 | -2/+2 | -0.003 | 0.652 | 0.9945 | 0.0025 | 45.9% |
| `portrait_skin_grain` | Balanced | 83,022 | 38,492 | 53.6% | 10.66 | 6,616 | 46.21 | 1.56 | 2 | -2/+2 | -0.023 | 1.013 | 0.9808 | 0.0036 | 64.8% |
| `portrait_skin_grain` | Compact | 83,022 | 29,662 | 64.3% | 9.77 | 6,766 | 44.95 | 2.08 | 3 | -3/+3 | -0.060 | 1.142 | 0.9737 | 0.0041 | 76.5% |
| `hair_edges_bokeh` (256×256) | Lossless | 85,628 | 85,550 | 0.1% | 9.19 | 24,326 | inf | 0.00 | 0 | +0/+0 | +0.000 | 0.000 | 1.0000 | 0.0000 | 19.3% |
| `hair_edges_bokeh` | Archival | 85,628 | 84,567 | 1.2% | 11.72 | 27,577 | 51.65 | 0.44 | 2 | -2/+2 | -0.002 | 0.444 | 0.9973 | 0.0018 | 44.5% |
| `hair_edges_bokeh` | Balanced | 85,628 | 68,129 | 20.4% | 10.61 | 26,799 | 47.67 | 1.11 | 2 | -2/+2 | -0.026 | 0.799 | 0.9919 | 0.0033 | 57.0% |
| `hair_edges_bokeh` | Compact | 85,628 | 61,500 | 28.2% | 9.40 | 25,026 | 47.12 | 1.26 | 3 | -3/+3 | -0.096 | 0.834 | 0.9911 | 0.0034 | 65.3% |
| `microtexture_pores` (256×256) | Lossless | 81,165 | 80,672 | 0.6% | 7.10 | 664 | inf | 0.00 | 0 | +0/+0 | +0.000 | 0.000 | 1.0000 | 0.0000 | 12.4% |
| `microtexture_pores` | Archival | 81,165 | 69,768 | 14.0% | 12.61 | 1,915 | 50.22 | 0.62 | 2 | -2/+2 | +0.002 | 0.614 | 0.9959 | 0.0024 | 32.3% |
| `microtexture_pores` | Balanced | 81,165 | 52,433 | 35.4% | 11.17 | 2,307 | 46.80 | 1.36 | 2 | -2/+2 | -0.012 | 0.933 | 0.9877 | 0.0034 | 45.6% |
| `microtexture_pores` | Compact | 81,165 | 48,035 | 40.8% | 10.69 | 2,377 | 45.68 | 1.76 | 3 | -3/+3 | -0.024 | 1.037 | 0.9835 | 0.0037 | 54.1% |
| `alpha_cutout_feather` (256×256) | Lossless | 176,342 | 175,529 | 0.5% | 9.43 | 46,060 | inf | 0.00 | 0 | +0/+0 | +0.000 | 0.000 | 1.0000 | 0.0000 | 28.1% |
| `alpha_cutout_feather` | Archival | 176,342 | 36,985 | 79.0% | 7.99 | 11,646 | 55.23 | 0.19 | 2 | -2/+2 | -0.000 | 0.195 | 0.9976 | 0.0010 | 77.6% |
| `alpha_cutout_feather` | Balanced | 176,342 | 26,997 | 84.7% | 7.25 | 10,958 | 51.63 | 0.45 | 2 | -2/+2 | -0.008 | 0.315 | 0.9923 | 0.0015 | 83.5% |
| `alpha_cutout_feather` | Compact | 176,342 | 22,719 | 87.1% | 7.09 | 10,888 | 50.67 | 0.56 | 3 | -3/+3 | -0.028 | 0.343 | 0.9903 | 0.0016 | 88.3% |
| `grayscale_portrait` (256×256) | Lossless | 33,183 | 33,059 | 0.4% | 2.04 | 170 | inf | 0.00 | 0 | +0/+0 | +0.000 | 0.000 | 1.0000 | 0.0000 | 16.8% |
| `grayscale_portrait` | Archival | 33,183 | 20,884 | 37.1% | 6.65 | 173 | 50.00 | 0.65 | 2 | -2/+2 | +0.002 | 0.649 | 0.9917 | 0.0021 | 45.8% |
| `grayscale_portrait` | Balanced | 33,183 | 16,878 | 49.1% | 5.70 | 176 | 46.43 | 1.48 | 2 | -2/+2 | -0.016 | 0.989 | 0.9811 | 0.0033 | 67.0% |
| `grayscale_portrait` | Compact | 33,183 | 14,811 | 55.4% | 5.20 | 173 | 45.37 | 1.89 | 3 | -3/+3 | -0.039 | 1.089 | 0.9758 | 0.0036 | 74.9% |
| `solid_color` (128×128) | All 4 | 364 | 331 | 9.1% | 0.36–0.45 | 1 | inf | 0.00 | 0 | +0/+0 | +0.000 | 0.000 | 1.0000 | 0.0000 | 100.0% |
| `edge_1x1` | All 4 | 69 | 69 | 0.0% | 0.01–0.03 | 1 | inf | 0.00 | 0 | +0/+0 | +0.000 | 0.000 | 1.0000 | 0.0000 | 0.0% |
| `edge_1x64` | All 4 | 93 | 93 / 88 | 0.0% / 5.4% | 0.02–0.04 | 64 / 57 | inf | 0.00 | 0 | +0/+0 | +0.000 | 0.000 | 1.0000 | 0.0000 | 28.1–34.4% |
| `edge_64x1` | Lossless–Cmp | 77 | 77–110 | 0.0% to -42.9% | 0.01–0.03 | 64–43 | inf–51.72 | 0.00–0.44 | 0–2 | -2/+1 | -0.109 to +0.055 | 0.000–0.328 | 1.0000–0.9999 | 0.0000–0.0023 | 39.1–50.8% |
| `edge_17x13` | Arch / Bal / Cmp | 418 | 376 / 335 / 343 | 10.0 / 19.9 / 17.9% | 0.06–0.07 | 221 | 50.68 / 47.17 / 46.73 | 0.56–1.38 | 2 / 2 / 3 | -3/+2 | -0.175 to +0.086 | 0.551–0.914 | 0.9993–0.9980 | 0.0022–0.0034 | 12.4–25.8% |

Notes on table metrics:
- On `alpha_cutout_feather`, `compute_metrics` averages across all 4 channels including pinned `alpha == 0` / `255`, inflating PSNR/MSE/MAE relative to visible RGB error alone.
- Under lossy presets, unique color count increases compared to the original (e.g., `portrait_skin_grain`: `4,380 -> 6,766`, `microtexture_pores`: `664 -> 2,377`) because 120°-phase-separated IGN dithering and uncoupled shadow rounding populate nearby truecolor shades (fewer stray shades than prior fully uncoupled rounding).
- `solid_color` is bit-exact and hits the lossless `Up` row bypass across all lossy presets (`331 B`, `100.0%` zeros, `PSNR = inf`).
- On tiny 1-row inputs such as `edge_64x1`, the default `skip_if_larger = true` returns the original 77-byte PNG unchanged.

### Zone-Split Quality (`VisualMask`: Detail `< 0.7`, Transition `0.7..0.99`, Smooth `>= 0.99`)

Measured by `eval_suite` on the same corpus (`*Ex%` = percentage of channel samples unchanged at error `0`):

| Image | Preset | Det % | Mid % | Sm % | Det MAE | Det Ex% | Mid MAE | Mid Ex% | Sm MAE | Sm Ex% |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `portrait_skin_grain` | Archival | 1.7% | 16.7% | 81.5% | 0.122 | 87.8% | 0.650 | 35.4% | 0.663 | 33.7% |
| `portrait_skin_grain` | Balanced | 1.7% | 16.7% | 81.5% | 0.522 | 48.0% | 0.975 | 27.8% | 1.031 | 24.9% |
| `portrait_skin_grain` | Compact | 1.7% | 16.7% | 81.5% | 0.522 | 47.9% | 1.205 | 25.9% | 1.142 | 24.7% |
| `hair_edges_bokeh` | Archival | 33.7% | 8.6% | 57.8% | 0.027 | 97.3% | 0.621 | 38.1% | 0.661 | 33.9% |
| `hair_edges_bokeh` | Balanced | 33.7% | 8.6% | 57.8% | 0.487 | 51.4% | 0.930 | 27.5% | 0.961 | 27.9% |
| `hair_edges_bokeh` | Compact | 33.7% | 8.6% | 57.8% | 0.486 | 51.4% | 1.007 | 27.6% | 1.012 | 27.9% |
| `microtexture_pores` | Archival | 5.0% | 73.3% | 21.7% | 0.310 | 69.0% | 0.621 | 38.2% | 0.659 | 34.1% |
| `microtexture_pores` | Balanced | 5.0% | 73.3% | 21.7% | 0.595 | 40.5% | 0.932 | 27.7% | 1.013 | 26.0% |
| `microtexture_pores` | Compact | 5.0% | 73.3% | 21.7% | 0.593 | 40.8% | 1.039 | 27.3% | 1.131 | 25.6% |
| `alpha_cutout_feather` | Archival | 12.6% | 5.9% | 81.6% | 0.174 | 82.6% | 0.491 | 51.1% | 0.177 | 82.3% |
| `alpha_cutout_feather` | Balanced | 12.6% | 5.9% | 81.6% | 0.437 | 56.7% | 0.684 | 43.1% | 0.270 | 80.2% |
| `alpha_cutout_feather` | Compact | 12.6% | 5.9% | 81.6% | 0.435 | 56.5% | 0.825 | 42.1% | 0.294 | 80.2% |
| `grayscale_portrait` | Archival | 1.7% | 18.1% | 80.2% | 0.062 | 93.8% | 0.652 | 35.1% | 0.661 | 33.9% |
| `grayscale_portrait` | Balanced | 1.7% | 18.1% | 80.2% | 0.484 | 51.7% | 0.940 | 27.6% | 1.010 | 24.8% |
| `grayscale_portrait` | Compact | 1.7% | 18.1% | 80.2% | 0.515 | 48.5% | 1.162 | 26.9% | 1.085 | 25.1% |

### Large Smooth Gradients (1920×1080)

Measured with `skip_if_larger = false` inside `eval_suite` (`Orig (B)` here is VelvetPNG's own `Lossless` output, so `Lossless` `Saved %` is self-relative `0.0%`; `MaxRowB` = worst per-row mean signed error in LSB; `MaxJ` = worst adjacent-pixel error jump in LSB; `Shift` = least-squares effective subpixel shift `(dx, dy)` in pixels):

| Image | Preset | Orig (B) | Out (B) | Saved % | Time (ms) | PSNR (dB) | MaxE | Bias | MaxRowB | MaxJ | Oklab ΔE | Zero % | Shift (dx, dy) px |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | :---: |
| `sky_gradient_1080p` | Lossless | 9,339 | 9,339 | 0.0% | 40.0 | inf | 0 | +0.000 | +0.000 | 0 | 0.0000 | 100.0% | `(+0.000, -0.000)` |
| `sky_gradient_1080p` | Archival | 9,339 | 9,339 | 0.0% | 21.3 | inf | 0 | +0.000 | +0.000 | 0 | 0.0000 | 100.0% | `(+0.000, -0.000)` |
| `sky_gradient_1080p` | Balanced | 9,339 | 9,339 | 0.0% | 21.0 | inf | 0 | +0.000 | +0.000 | 0 | 0.0000 | 100.0% | `(+0.000, -0.000)` |
| `sky_gradient_1080p` | Compact | 9,339 | 9,339 | 0.0% | 19.6 | inf | 0 | +0.000 | +0.000 | 0 | 0.0000 | 100.0% | `(+0.000, -0.000)` |
| `studio_vignette_1080p` | Lossless | 304,696 | 304,696 | 0.0% | 118.1 | inf | 0 | +0.000 | +0.000 | 0 | 0.0000 | 93.6% | `(-0.000, -0.000)` |
| `studio_vignette_1080p` | Archival | 304,696 | 279,337 | 8.3% | 185.2 | 49.10 | 1 | -0.549 | -0.885 | 2 | 0.0029 | 95.5% | `(+0.205, +0.091)` |
| `studio_vignette_1080p` | Balanced | 304,696 | 182,192 | 40.2% | 157.3 | 46.96 | 2 | -0.555 | -0.941 | 4 | 0.0033 | 95.8% | `(+0.218, +0.293)` |
| `studio_vignette_1080p` | Compact | 304,696 | 145,840 | 52.1% | 151.4 | 45.72 | 3 | -0.747 | -1.185 | 5 | 0.0040 | 96.4% | `(+0.299, +0.406)` |

On pure synthetic 1080p gradients:
- **1D vertical gradients (`sky_gradient_1080p`):** Per-row lossless `Paeth`/`Up` bypass yields exact `9,339 B` (`0.0%` vs `Lossless`, `100.0%` zeros, `PSNR = inf`, zero shift) across all lossy presets in ~20–21 ms.
- **2D radial vignette (`studio_vignette_1080p`):** Tightening `Compact` to `q_smooth = 4.0` / `dz_smooth = 3.0` with Weber shadow protection, 120°-phase-separated IGN, and smooth chroma-coupling spread-tolerance ramps cuts `Compact` shift from `(+0.524, +0.564)` down to **`(+0.299, +0.406) px`**, drops `MaxJ` from `6` back to **`5`**, lifts `PSNR` from `44.13` to **`45.72 dB` (`+1.59 dB`)**, and retains `52.1%` savings (`146 KB` vs `225 KB` in `v0.2.2`). `Balanced` sits at `182 KB` (`40.2%`, `46.96 dB`, `Shift (+0.218, +0.293) px`).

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
  - PNG `Average` floor rounding `(a + b) >> 1` combined with deadzone stalling still produces residual negative bias and subpixel shift on smooth rising slopes: `Archival` keeps `sd_gain = 0.0` (`studio_vignette_1080p` `MaxRowB -0.885` LSB, `Shift (+0.205, +0.091) px`), `Balanced` (`sd_gain = 0.25`, loop DC gain `1.00`, mask-scaled by `ts^2`) shows `MaxRowB -0.941` LSB and `Shift (+0.218, +0.293) px`, and `Compact` (`q_smooth = 4.0`, `dz_smooth = 3.0`, `sd_gain = 0.25`) shows `MaxRowB -1.185` LSB and `Shift (+0.299, +0.406) px`.
  - When RGB channel residuals differ by more than `couple_spread` (`1.25` LSB at `Balanced`–`Max`), channels are still quantized independently, so strongly chromatic gradients with opposite slopes across channels can develop small directional chroma offsets.
  - Under strong contrast stretching (e.g., 6× local stretch), chroma-coupled quantization can group low-spread gradient grain into slightly larger 2–3 px monochrome clusters compared to uncoupled per-channel noise.
  - Hard-threshold deadzone quantization with non-zero minimum step `k >= 1` creates a jump from `0` to `±step` at `|x| = dz`. At `Y >= 55`, `Archival` (`1.5 ± 0.25`), `Balanced`, and `Max` sit clear of integer residual boundaries, whereas `Compact` (`dz_smooth = 3.0 ± 0.35`) and intermediate `quality` intervals (`q = 10..=18`, `31..=45`, `61..=84`, `89..=98`) straddle integers under `±0.5 * dither_amp` (strict interior crossings); in deep shadows (`Y < 55`), Weber scaling (`0.60..1.0`) sweeps `dz` across integer boundaries. In addition, `max_e_clamp = (max_err - 1e-4).ceil()` produces 1-LSB clamp transitions at `q = 50 -> 51` (`2 -> 3`) and `q = 80 -> 81` (`3 -> 4`).
  - 16-bit PNGs are explicitly rejected (`Error::UnsupportedBitDepth(16)`).
  - `VelvetAvg` is a single-pass sequential 2D DPCM loop (holding only one rolling previous row when `keep_recon = false`, plus two rolling `f32` error-accumulator rows when `sd_gain > 0.0`, i.e., `q >= 26`). Under `parallel`, single-image workloads parallelize `VisualMask` strip computation (`>= 65,536` pixels), while `optimize_png_bytes_sequential`, `optimize_raw_pixels_sequential`, `optimize_raw_pixels_sequential_with_metadata`, and batch CLI workers run strictly single-threaded within each image (no nested Rayon fan-out).

## License

Dual-licensed under either:

- MIT License ([LICENSE-MIT](LICENSE-MIT))
- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))

at your option.
