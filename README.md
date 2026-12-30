# VelvetPNG

Pure-Rust (`#![forbid(unsafe_code)]`) perceptual near-lossless truecolor PNG optimizer for photographs, smooth tonal gradients, and fine microtextures (skin transitions, specular catchlights, eyes, hair strands, eyelashes, pores, subtle grain, and bokeh).

Dual-licensed under `MIT OR Apache-2.0`.

## Overview & Design

`velvetpng` keeps outputs in continuous 8-bit truecolor (`Gray8`, `GrayAlpha8`, `Rgb8`, or `Rgba8`, automatically compacted whenever lossless) without palette quantization, preserving continuous tonal depth across hundreds of thousands of colors.

### Production Engine (`src/engine/velvet_lattice.rs` — `VelvetLattice`)

- **Shared Discrete Residual Lattices**: Keeps scanline residuals on shared integer lattices (`2Z`, `3Z`, or nested dyadic `4Z ⊂ 2Z`) instead of continuous mask-scaled floating-point steps, collapsing Huffman symbol alphabets while keeping worst-case error strictly bounded and avoiding excess high-frequency grain.
- **Per-Row Filter Strategy (`FilterMode`)**:
  - `q = 1..=35` (`Archival` = `25`) runs a fast 5-filter lossless SAD pre-screen (parallelized under `parallel` for images with `>= 65,536` pixels) keeping the top 2 candidate PNG filters per scanline, scored by running symbol entropy (`FilterMode::Top2`).
  - `q = 36..=100` (`Balanced` = `50`, `Compact` = `80`) uses fixed isotropic PNG `Average` on `y >= 1` (`Sub` on row `0`).
- **Lossless 1D Row Bypass**: On `y >= 1`, skips lossy quantization and emits exact `Up` when `orig_row == prev_row` (`100%` zero residuals, no redundant row copy). When `orig_row` is horizontally constant (`orig_row[bpp..] == orig_row[..row_bytes - bpp]`), emits exact `Paeth` (column-0 vertical delta + zeros) if `prev_row` is also horizontally constant, or falls back to exact `Sub` (column-0 raw pixel + zeros) when `prev_row` varies horizontally. This keeps 1D vertical gradients, letterbox bars, and flat cutout rows bit-exact (`PSNR = inf`, zero bias).
- **Degenerate Width Handling**: When `width <= 1`, every pixel has `x == 0`, so `VelvetLattice` delegates directly to lossless adaptive filtering (`Up` on `y >= 1`).
- **Alpha-Aware Perceptual Visual Mask (`src/mask.rs`)**: Computes Sobel gradient magnitude, 4-neighbor Laplacian detail energy, opponent chroma gradients, and alpha-boundary gradients with 3×3 max dilation in bounded horizontal strips (`STRIP_ROWS = 64`) with reusable per-worker row scratch buffers. Drives the `edge_t` / `mid_t` lattice transitions (`q < 25` and `q < 50` keep sharp details below `edge_t` bit-exact lossless `q_edge = 1`; `Compact` keeps mid-textures and details below `mid_t` on the nested `2Z` sub-lattice).
- **Frequency-Guided Tie-Breaking & Smooth Deadzone**: When two neighboring lattice points are equidistant from the original sample, `Archival` and `Compact` (`freq_tie = true`) pick the symbol with higher running + current-row frequency (breaking further ties toward the smaller-magnitude residual). `Compact` adds a smooth-zone deadzone (`dz_smooth = 2.1` for `m >= mid_t`) and shadow cap (`shadow_luma = 45.0`, `q_shadow = 2`). Inside `snap_lattice_strict`, smooth-zone zero-snapping uses `dz_cap = max(max_e, floor(dz_smooth))` so `±2` speckle in dark smooth areas collapses to `0` while keeping `|r| >= 3` on the `2Z` sub-lattice (`MaxE <= 1` on nonzero shadow lattice steps).
- **Alpha & Cutout-Boundary Protection**: Strictly pins `x == 0`, `alpha == 0`, `alpha == 255`, RGB channels under `alpha == 0`, and non-transparent (`a > 0`) RGB pixels directly adjacent (`left`, `up`, and `up_left` under `Paeth`) to `alpha == 0`. On non-bypass rows, semi-transparent alpha (`1..=254`) snaps onto `2Z` (`clamp(1, 254)`, `dz_smooth = 0.0`, `freq_tie = false`, `MaxE <= 1`) without consulting RGB luminance or shared RGB symbol frequencies (`q < 25` and `36..=49` still consult `VisualMask` `edge_t`, and 1D lossless bypass checks full-row RGB+A equality/constancy).
- **Compression**: Compacts color layouts losslessly when exact and encodes with `flate2` (`zlib-rs`).

## Presets

| Preset | Quality | Quality Band | Lattice & Filter | Strict `MaxE` | Intended Use |
| --- | :---: | :---: | --- | :---: | --- |
| `lossless` | `0` | `0` | Bit-exact adaptive | `0` (`PSNR = inf`) | Bit-exact layout compaction, metadata control, optimal adaptive filtering (preserves hidden RGB under `alpha == 0` unless explicitly cleared) |
| `archival` | `25` | `1..=35` | `2Z`, `Top2`, `freq_tie` | `<= 1` (`PSNR ~51.1 dB`) | Near-transparent archival photography & portraits (`q < 25` keeps sharp details lossless `q_edge = 1`) |
| `balanced` | `50` | `36..=65` | `3Z`, `Average` | `<= 1` (`PSNR ~49.9 dB`) | Everyday photos and renders with minimal subpixel shift (`q < 50` keeps sharp details lossless `q_edge = 1`) |
| `compact` | `80` | `66..=100` | `4Z ⊂ 2Z`, `Average`, `dz = 2.1`, `freq_tie` | `<= 2` (`<= 1` mid/edge) | Higher compression above `balanced` (`mid_t`: `0.85` at `66` → `0.55` at `80` → `0.30` at `100`, `edge_t = 0.30`, `shadow_luma = 45.0`, `q_shadow = 2`) |

## Benchmark Results

Measured in `--release` via `cargo run --release --example eval_suite` (`skip_if_larger = false` in harness to expose raw engine behavior on tiny/degenerate inputs; `eval_suite` emits 200% zoomed crops and 16× amplified difference maps into `eval_artifacts/final_presets`):

| Image | Preset | Orig (B) | Out (B) | Saved % | Time (ms) | Uniq Colors | PSNR (dB) | MSE | MaxE | Min/Max | Bias | MAE | SSIM | Oklab ΔE | Zero % |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | :---: | ---: | ---: | ---: | ---: | ---: |
| `portrait_skin_grain` (256×256) | Lossless | 83,022 | 81,557 | 1.8% | 8.22 | 4,380 | inf | 0.00 | 0 | +0/+0 | +0.000 | 0.000 | 1.0000 | 0.0000 | 16.7% |
| `portrait_skin_grain` | Archival | 83,022 | 52,224 | 37.1% | 16.49 | 5,457 | 51.16 | 0.50 | 1 | -1/+1 | -0.044 | 0.498 | 0.9946 | 0.0021 | 48.1% |
| `portrait_skin_grain` | Balanced | 83,022 | 48,240 | 41.9% | 10.74 | 7,480 | 49.91 | 0.66 | 1 | -1/+1 | -0.003 | 0.665 | 0.9945 | 0.0026 | 45.9% |
| `portrait_skin_grain` | Compact | 83,022 | 37,082 | 55.3% | 9.59 | 8,897 | 46.38 | 1.50 | 2 | -2/+2 | -0.061 | 0.997 | 0.9853 | 0.0037 | 70.2% |
| `hair_edges_bokeh` (256×256) | Lossless | 85,628 | 85,550 | 0.1% | 9.61 | 24,326 | inf | 0.00 | 0 | +0/+0 | +0.000 | 0.000 | 1.0000 | 0.0000 | 19.3% |
| `hair_edges_bokeh` | Archival | 85,628 | 61,437 | 28.3% | 14.79 | 9,355 | 51.14 | 0.50 | 1 | -1/+1 | +0.002 | 0.501 | 0.9975 | 0.0023 | 53.3% |
| `hair_edges_bokeh` | Balanced | 85,628 | 63,512 | 25.8% | 10.36 | 28,849 | 49.92 | 0.66 | 1 | -1/+1 | -0.006 | 0.663 | 0.9971 | 0.0028 | 49.8% |
| `hair_edges_bokeh` | Compact | 85,628 | 58,451 | 31.7% | 8.07 | 26,542 | 47.66 | 1.11 | 2 | -2/+2 | -0.117 | 0.806 | 0.9934 | 0.0033 | 64.6% |
| `microtexture_pores` (256×256) | Lossless | 81,165 | 80,672 | 0.6% | 7.16 | 664 | inf | 0.00 | 0 | +0/+0 | +0.000 | 0.000 | 1.0000 | 0.0000 | 12.4% |
| `microtexture_pores` | Archival | 81,165 | 60,191 | 25.8% | 15.77 | 1,547 | 51.15 | 0.50 | 1 | -1/+1 | +0.014 | 0.499 | 0.9960 | 0.0021 | 12.0% |
| `microtexture_pores` | Balanced | 81,165 | 52,606 | 35.2% | 10.85 | 2,124 | 49.90 | 0.67 | 1 | -1/+1 | +0.002 | 0.665 | 0.9957 | 0.0026 | 34.2% |
| `microtexture_pores` | Compact | 81,165 | 44,190 | 45.6% | 10.54 | 2,812 | 46.47 | 1.46 | 2 | -2/+2 | +0.017 | 0.981 | 0.9889 | 0.0037 | 51.7% |
| `alpha_cutout_feather` (256×256) | Lossless | 176,342 | 175,529 | 0.5% | 9.44 | 46,060 | inf | 0.00 | 0 | +0/+0 | +0.000 | 0.000 | 1.0000 | 0.0000 | 28.1% |
| `alpha_cutout_feather` | Archival | 176,342 | 31,034 | 82.4% | 10.59 | 10,171 | 55.51 | 0.18 | 1 | -1/+1 | -0.012 | 0.183 | 0.9975 | 0.0009 | 81.4% |
| `alpha_cutout_feather` | Balanced | 176,342 | 29,918 | 83.0% | 7.35 | 11,896 | 54.35 | 0.24 | 1 | -1/+1 | -0.001 | 0.239 | 0.9973 | 0.0012 | 80.7% |
| `alpha_cutout_feather` | Compact | 176,342 | 24,956 | 85.8% | 6.45 | 12,257 | 51.48 | 0.46 | 2 | -2/+2 | -0.023 | 0.323 | 0.9936 | 0.0016 | 87.8% |
| `grayscale_portrait` (256×256) | Lossless | 33,183 | 33,059 | 0.4% | 2.06 | 170 | inf | 0.00 | 0 | +0/+0 | +0.000 | 0.000 | 1.0000 | 0.0000 | 16.8% |
| `grayscale_portrait` | Archival | 33,183 | 22,231 | 33.0% | 6.47 | 172 | 51.16 | 0.50 | 1 | -1/+1 | -0.034 | 0.498 | 0.9938 | 0.0016 | 46.7% |
| `grayscale_portrait` | Balanced | 33,183 | 19,518 | 41.2% | 4.71 | 173 | 49.90 | 0.66 | 1 | -1/+1 | +0.003 | 0.665 | 0.9916 | 0.0022 | 46.2% |
| `grayscale_portrait` | Compact | 33,183 | 14,806 | 55.4% | 3.91 | 174 | 46.42 | 1.48 | 2 | -2/+2 | -0.047 | 0.991 | 0.9813 | 0.0033 | 69.8% |
| `solid_color` (128×128) | All 4 | 364 | 331 | 9.1% | 0.37–0.77 | 1 | inf | 0.00 | 0 | +0/+0 | +0.000 | 0.000 | 1.0000 | 0.0000 | 100.0% |
| `edge_1x1` | All 4 | 69 | 69 | 0.0% | 0.01–0.02 | 1 | inf | 0.00 | 0 | +0/+0 | +0.000 | 0.000 | 1.0000 | 0.0000 | 0.0% |
| `edge_1x64` | All 4 | 93 | 93 / 88 | 0.0% / 5.4% | 0.02–0.03 | 64 / 57 | inf | 0.00 | 0 | +0/+0 | +0.000 | 0.000 | 1.0000 | 0.0000 | 28.1–34.4% |
| `edge_64x1` | Lossless–Cmp | 77 | 77–110 | 0.0% to -42.9% | 0.01–0.02 | 64–29 | inf–48.71 | 0.00–0.88 | 0–2 | -2/+1 | -0.438 to +0.055 | 0.000–0.438 | 1.0000–0.9998 | 0.0000–0.0030 | 39.1–61.7% |
| `edge_17x13` | Arch / Bal / Cmp | 418 | 357 / 321 / 286 | 14.6 / 23.2 / 31.6% | 0.05–0.07 | 221 | 51.46 / 50.26 / 46.39 | 0.46–1.49 | 1 / 1 / 2 | -2/+2 | -0.507 to +0.003 | 0.465–0.977 | 0.9994–0.9981 | 0.0020–0.0033 | 15.8–29.7% |

Notes on table metrics:
- On `alpha_cutout_feather`, `compute_metrics` averages across all 4 channels including pinned `alpha == 0` / `255`, inflating PSNR/MSE/MAE relative to visible RGB error alone.
- Under lossy presets, unique color count can increase compared to the original (e.g., `portrait_skin_grain`: `4,380 -> 8,897`) because per-channel lattice rounding populates adjacent truecolor shades around the original values while collapsing the filtered residual alphabet.
- `solid_color` is bit-exact and hits the lossless `Up` row bypass across all lossy presets (`331 B`, `100.0%` zeros, `PSNR = inf`).
- On tiny 1-row inputs such as `edge_64x1`, the default `skip_if_larger = true` returns the original 77-byte PNG unchanged.

### Zone-Split Quality (`VisualMask`: Detail `< 0.7`, Transition `0.7..0.99`, Smooth `>= 0.99`)

Measured by `eval_suite` on the same corpus (`*Ex%` = percentage of channel samples unchanged at error `0`):

| Image | Preset | Det % | Mid % | Sm % | Det MAE | Det Ex% | Mid MAE | Mid Ex% | Sm MAE | Sm Ex% |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `portrait_skin_grain` | Archival | 1.7% | 16.7% | 81.5% | 0.496 | 50.4% | 0.499 | 50.1% | 0.498 | 50.2% |
| `portrait_skin_grain` | Balanced | 1.7% | 16.7% | 81.5% | 0.668 | 33.2% | 0.661 | 33.9% | 0.665 | 33.5% |
| `portrait_skin_grain` | Compact | 1.7% | 16.7% | 81.5% | 0.590 | 45.6% | 0.977 | 26.1% | 1.009 | 24.8% |
| `hair_edges_bokeh` | Archival | 33.7% | 8.6% | 57.8% | 0.503 | 49.7% | 0.506 | 49.4% | 0.499 | 50.1% |
| `hair_edges_bokeh` | Balanced | 33.7% | 8.6% | 57.8% | 0.666 | 33.4% | 0.660 | 34.0% | 0.662 | 33.8% |
| `hair_edges_bokeh` | Compact | 33.7% | 8.6% | 57.8% | 0.521 | 48.9% | 0.977 | 26.3% | 0.946 | 27.9% |
| `microtexture_pores` | Archival | 5.0% | 73.3% | 21.7% | 0.497 | 50.3% | 0.499 | 50.1% | 0.496 | 50.4% |
| `microtexture_pores` | Balanced | 5.0% | 73.3% | 21.7% | 0.665 | 33.5% | 0.667 | 33.3% | 0.658 | 34.2% |
| `microtexture_pores` | Compact | 5.0% | 73.3% | 21.7% | 0.799 | 34.7% | 0.993 | 25.5% | 0.982 | 26.2% |
| `alpha_cutout_feather` | Archival | 12.6% | 5.9% | 81.6% | 0.398 | 60.2% | 0.426 | 57.4% | 0.132 | 86.8% |
| `alpha_cutout_feather` | Balanced | 12.6% | 5.9% | 81.6% | 0.505 | 49.5% | 0.535 | 46.5% | 0.176 | 82.4% |
| `alpha_cutout_feather` | Compact | 12.6% | 5.9% | 81.6% | 0.506 | 54.5% | 0.755 | 40.9% | 0.263 | 80.3% |
| `grayscale_portrait` | Archival | 1.7% | 18.1% | 80.2% | 0.520 | 48.0% | 0.495 | 50.5% | 0.499 | 50.1% |
| `grayscale_portrait` | Balanced | 1.7% | 18.1% | 80.2% | 0.687 | 31.3% | 0.665 | 33.5% | 0.664 | 33.6% |
| `grayscale_portrait` | Compact | 1.7% | 18.1% | 80.2% | 0.551 | 48.5% | 0.985 | 25.7% | 1.001 | 25.1% |

### Large Smooth Gradients (1920×1080)

Measured with `skip_if_larger = false` inside `eval_suite` (`Orig (B)` here is VelvetPNG's own `Lossless` output, so `Lossless` `Saved %` is self-relative `0.0%`; `MaxRowB` = worst per-row mean signed error in LSB; `MaxJ` = worst adjacent-pixel error jump in LSB; `Shift` = least-squares effective subpixel shift `(dx, dy)` in pixels):

| Image | Preset | Orig (B) | Out (B) | Saved % | Time (ms) | PSNR (dB) | MaxE | Bias | MaxRowB | MaxJ | Oklab ΔE | Zero % | Shift (dx, dy) px |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | :---: |
| `sky_gradient_1080p` | Lossless | 9,339 | 9,339 | 0.0% | 44.6 | inf | 0 | +0.000 | +0.000 | 0 | 0.0000 | 100.0% | `(+0.000, -0.000)` |
| `sky_gradient_1080p` | Archival | 9,339 | 9,339 | 0.0% | 28.2 | inf | 0 | +0.000 | +0.000 | 0 | 0.0000 | 100.0% | `(+0.000, -0.000)` |
| `sky_gradient_1080p` | Balanced | 9,339 | 9,339 | 0.0% | 21.9 | inf | 0 | +0.000 | +0.000 | 0 | 0.0000 | 100.0% | `(+0.000, -0.000)` |
| `sky_gradient_1080p` | Compact | 9,339 | 9,339 | 0.0% | 20.8 | inf | 0 | +0.000 | +0.000 | 0 | 0.0000 | 100.0% | `(+0.000, -0.000)` |
| `studio_vignette_1080p` | Lossless | 304,696 | 304,696 | 0.0% | 125.8 | inf | 0 | +0.000 | +0.000 | 0 | 0.0000 | 93.6% | `(-0.000, -0.000)` |
| `studio_vignette_1080p` | Archival | 304,696 | 181,342 | 40.5% | 205.6 | 51.16 | 1 | -0.121 | -0.527 | 2 | 0.0022 | 97.4% | `(+0.117, +0.788)` |
| `studio_vignette_1080p` | Balanced | 304,696 | 279,337 | 8.3% | 139.8 | 49.10 | 1 | -0.549 | -0.885 | 2 | 0.0029 | 95.5% | `(+0.205, +0.091)` |
| `studio_vignette_1080p` | Compact | 304,696 | 232,080 | 23.8% | 116.5 | 43.73 | 2 | -1.138 | -1.826 | 3 | 0.0053 | 96.9% | `(+0.646, +0.601)` |

On pure synthetic 1080p gradients:
- **1D vertical gradients (`sky_gradient_1080p`):** Per-row lossless `Paeth`/`Up` bypass yields exact `9,339 B` (`0.0%` vs `Lossless`, `100.0%` zeros, `PSNR = inf`, zero shift) across all lossy presets in ~21–28 ms.
- **2D radial vignette (`studio_vignette_1080p`):** Adaptive `Top2` in `Archival` (`2Z`, `MaxE 1`) drops size to `181,342 B` (`40.5%` savings, `51.16 dB`), whereas fixed `Average` in `Balanced` (`3Z`, `MaxE 1`) sits at `279,337 B` (`8.3%`, `49.10 dB`, low shift `(+0.205, +0.091) px`). `Compact` (`4Z ⊂ 2Z`, `dz_smooth = 2.1`, `MaxE 2`) reaches `232,080 B` (`23.8%`, `43.73 dB`, `Shift (+0.646, +0.601) px`).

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
- **Multi-threaded library without CLI** (`default-features = false, features = ["parallel"]`): enables parallel `VisualMask` strip computation and `Archival` top-2 filter pre-screening via `rayon` for images with `>= 65,536` pixels.
- **Default (`cli`)**: enables `clap` + `parallel` (plus Unix-only `xattr` and `libc`) for the CLI binary, parallel `VisualMask`, parallel top-2 pre-screening, and parallel batch file processing.

```toml
[dependencies]
# Single-threaded library (minimal dependencies):
velvetpng = { version = "0.4", default-features = false }

# Or with parallel VisualMask / top-2 pre-screen (no CLI dependencies):
# velvetpng = { version = "0.4", default-features = false, features = ["parallel"] }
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
  - Because `Archival` (`q = 1..=35`) uses adaptive `Top2` filter selection (`2Z` lattice) while `Balanced` (`q = 36..=65`) uses fixed `Average` (`3Z` lattice), `Balanced` can produce larger outputs than `Archival` on pure or near-pure smooth gradients (`hair_edges_bokeh`: `63,512` vs `61,437 B`, `+3.4%`; `studio_vignette_1080p`: `279,337` vs `181,342 B`, `+54.0%`). Conversely, `Balanced` maintains substantially lower subpixel shift on `studio_vignette_1080p` (`(+0.205, +0.091) px` vs `Archival` `(+0.117, +0.788) px`).
  - On `Compact` (`q = 66..=100`), `dz_smooth = 2.1` collapses small residuals to `0` (`dz_cap = max(max_e, floor(dz_smooth)) = 2` in smooth regions, including smooth deep shadows where `luma < 45`). This suppresses `±2` speckle in dark smooth areas while keeping `MaxE <= 2`, but introduces negative bias and subpixel shift on pure shallow ramps such as `studio_vignette_1080p` (`MaxRowB -1.826` LSB, `Shift (+0.646, +0.601) px`). Nonzero lattice steps in deep shadows and all mid-texture/detail pixels (`m < mid_t`) stay strictly within `2Z` (`MaxE <= 1`).
  - `quality` maps onto three discrete bands (`1..=35`, `36..=65`, `66..=100`), so filter selection and lattice step transition discretely at `q = 35 -> 36` and `q = 65 -> 66`.
  - 16-bit PNGs are explicitly rejected (`Error::UnsupportedBitDepth(16)`).
  - `VelvetLattice` runs a single-pass sequential 2D DPCM loop (holding only one rolling previous row when `keep_recon = false`, plus two rolling `RowBuf` buffers for `Top2` / entropy tie-breaking). Under `parallel`, single-image workloads parallelize `VisualMask` strip computation and `Top2` 5-filter SAD pre-screening (`>= 65,536` pixels), while `optimize_png_bytes_sequential`, `optimize_raw_pixels_sequential`, `optimize_raw_pixels_sequential_with_metadata`, and batch CLI workers run strictly single-threaded within each image (no nested Rayon fan-out).

## License

Dual-licensed under either:

- MIT License ([LICENSE-MIT](LICENSE-MIT))
- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))

at your option.
