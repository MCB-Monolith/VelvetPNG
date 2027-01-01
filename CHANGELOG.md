# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.5.1] - 2027-01-01

### Changed
- **Reworked `Compact` (`q = 66..=100`, `q = 80`) to chroma-coupled, luma-spike-guarded `4Z` (`src/engine/velvet_lattice.rs`):** In `v0.5.0`, `Compact`'s `shadow_lo = 40 / shadow_hi = 72` gate and `mid_t = 0.55` downgraded most dark-key portraits back to `3Z` (`Balanced`), while independent per-channel `5Z` rounding introduced `(±2, ±2, ±2)` luminance spikes and coarse chromatic noise on bright smooth areas. `Compact` now uses zero-deadzone `4Z` (`q_smooth = q_mid = q_shadow = 4`, `mid_t == edge_t`, `edge_t: 0.25 -> 0.22 -> 0.18`, `freq_tie = true`, `strict MaxE <= 2`) with:
  - Shared RGB coupling (`couple_spread_x3 = 6`, i.e., `<= 2.0` LSB from mean residual) snapping all three channels onto one common `4Z` residual when within tolerance.
  - Exact integer BT.601 luma-spike fallback (`max_luma_milli_err = 1800`, falling back strictly to `3Z` / `MaxE <= 1`) on `Rgb8`/`Rgba8`, eliminating `(±2, ±2, ±2)` and `(±2, ±2, ±1)` luminance spikes while keeping dark-key portraits compact (`Gray8`/`GrayAlpha8` omit RGB coupling and the luma-spike guard).
  - **`Archival` (`q = 1..=35`) and `Balanced` (`q = 36..=65`) remain completely unchanged.**
  - `eval_suite` gains on `Compact`: `studio_vignette_1080p` drops from `225,649 B` (`25.9%`, `43.79 dB`) to `142,560 B` (`53.2%`, `45.87 dB`, `Bias -1.093 -> -0.785`); `portrait_skin_grain` drops `38,966 -> 37,235 B` (`55.2%`, `45.20 -> 47.04 dB`); `microtexture_pores` drops `43,718 -> 40,096 B` (`50.6%`, `45.23 -> 47.27 dB`); `hair_edges_bokeh` improves `47.34 -> 48.73 dB` (`72,410 B`).
  - Restored `run_freq` / `row_freq` tracking strictly for non-alpha channels when `freq_tie = true` (including skipping alpha bytes on 1D lossless bypass rows); semi-transparent alpha (`1..=254`) remains strictly isolated on `2Z` (`freq_tie = false`, `clamp(1, 254)`, `MaxE <= 1`).
- **Updated `tests/engine_invariants.rs`:** Replaced the `5Z` / `Compact` shadow-ramp test with `velvet_lattice_enforces_compact_4z_coupling_luma_guard_and_archival_shadow_ramp`, covering `4Z`/`3Z` residual invariants, shared RGB `4Z` coupling, BT.601 `<= 1800` milli-LSB luma-spike fallback (with `e == 0` boundary fallback handling), `Gray8` `±2` activity, and `Archival`'s `45..65` IGN ramp + exact `luma == 45` boundary.

## [0.5.0] - 2026-12-30

### Changed
- **Zero-deadzone odd residual lattices and IGN-ramped shadow protection (`src/engine/velvet_lattice.rs`):** Eliminated frequency-guided midpoint tie-breaking (`freq_tie`) and smooth-zone deadzone clipping (`dz_smooth`), which snapped `r = +1 -> 0` on `2Z` (`Archival`) and clipped subtle film grain into flat plateaus with steep steps on `4Z` (`Compact`). Odd lattices (`3Z`, `5Z`) have no equidistant midpoint ties, removing tie-snap bias and preserving natural grain variance across all presets:
  - **`Archival` (`q = 25`, band `1..=35`):** Switched from `2Z` + `freq_tie` to zero-deadzone `3Z` (`strict MaxE <= 1`) with wider detail protection (`edge_t`: `0.85 -> 0.65 -> 0.36`, `hair_edges_bokeh` `DetEx 99.0%` / `DetMAE 0.010`, `microtexture_pores` `DetEx 82.5%` / `DetMAE 0.175`) and IGN-ramped lossless deep-shadow protection (`q_shadow = 1` for `luma <= 45.0`, blending smoothly to `3Z` over `45.0..65.0`). Trade-off: larger archival files on dark scenes in exchange for bit-exact deep shadows and zero tie-snap shift (`studio_vignette_1080p` shift drops from `(+0.542, +0.475)` to `(+0.205, +0.093) px`).
  - **`Balanced` (`q = 50`, band `36..=65`):** Unchanged `3Z` zero-deadzone isotropic `Average` (`edge_t`: `0.35 -> 0.30 -> 0.25`, `strict MaxE <= 1`).
  - **`Compact` (`q = 80`, band `66..=100`):** Switched from `4Z`/`2Z` + `dz_smooth = 2.1` + `freq_tie` to zero-deadzone `5Z`/`3Z`/`1Z` (`strict MaxE <= 2`, `mid_t`: `0.85 -> 0.55 -> 0.35`, `edge_t`: `0.25 -> 0.22 -> 0.18`) with IGN-ramped shadow protection (`q_shadow = 3`, `MaxE <= 1` for `luma <= 40.0`, blending smoothly to `5Z` over `40.0..72.0`). Cuts `studio_vignette_1080p` shift from `(+0.646, +0.601)` to `(+0.395, +0.283) px` while increasing savings from `23.8%` to `25.9%` (`225,649 B`); on `portrait_skin_grain`, `Bias` improves from `-0.060` to `-0.012`.
- **Removed `freq_tie`, `dz_smooth`, `shadow_luma`, and rolling `[u32; 256]` histograms from `VelvetLattice`:** Replaced `VelvetLatticeParams::{dz_smooth, shadow_luma, freq_tie}` with `{shadow_lo, shadow_hi}`. Semi-transparent alpha (`1..=254`) remains strictly independent on `2Z` (`clamp(1, 254)`, `MaxE <= 1`), never reading RGB luminance or shadow IGN transitions.
- **Updated `tests/engine_invariants.rs`:** Verified `3Z`/`5Z` odd-lattice bounds (including nonzero `3Z`/`5Z` residual counts), IGN transition ramps (`45..65` on `Archival`, `40..72` on `Compact`) with exact integer BT.601 `luma_milli` boundary checks (`RGB(45,45,45)`, `RGB(56,46,11)`, `RGB(10,58,26)`), bit-exact `Archival` deep shadows (`err == 0` for `luma <= 45.0`), `Compact` `q_shadow = 3` (`3Z`, `err <= 1` for `luma <= 40.0`), strict isotropic `Average` filter counts across all three presets (removing the stale `if preset != Preset::Archival` branch), and non-vacuous alpha independence on all three presets (`m = 0.85`).

### Removed
- Removed `VelvetLatticeParams::dz_smooth`, `VelvetLatticeParams::shadow_luma`, `VelvetLatticeParams::freq_tie`, and per-row/running symbol-frequency tracking from `src/engine/velvet_lattice.rs`.

## [0.4.1] - 2026-12-30

### Fixed
- **Restored active `VisualMask` detail protection across all `quality = 1..=100` values and presets (`src/engine/velvet_lattice.rs`):** In `v0.4.0`, `edge_t` dropped to `0.0` at both `Archival` (`q = 25`) and `Balanced` (`q = 50`), disabling detail protection completely because `VisualMask` never drops below `0.15`. `VelvetLatticeParams::from_quality` now keeps `q_edge = 1` (bit-exact lossless sharp details) and a strictly monotonically non-increasing `edge_t > 0.15` across every `q` in `1..=100`:
  - **`Archival` (`q = 25`, band `1..=35`):** `edge_t` ramps `0.85 (q=1) -> 0.55 (q=25) -> 0.35 (q=35)`. `eval_suite` `Det MAE` recovers from `0.503/0.496/0.497` (`v0.4.0`) to `0.022/0.098/0.311` (`hair_edges_bokeh` `DetEx 97.8%`, beating `v0.3.1` `97.3%`).
  - **`Balanced` (`q = 50`, band `36..=65`):** `edge_t` ramps `0.35 (q=36) -> 0.30 (q=50) -> 0.25 (q=65)`. `eval_suite` `Det MAE` drops from `0.666/0.668/0.665` (`v0.4.0`) to `0.081/0.304/0.648` (`hair_edges_bokeh` `DetEx 91.9%`, vs `51.4%` in `v0.3.1`).
  - **`Compact` (`q = 80`, band `66..=100`):** `edge_t` ramps `0.25 (q=66) -> 0.22 (q=80) -> 0.18 (q=100)` (`q_edge = 1`, lossless sharp details) and `mid_t` ramps `0.85 (q=66) -> 0.55 (q=80) -> 0.35 (q=100)` (strictly `mid_t > edge_t`, keeping `0.22..0.55` on `2Z` with `MaxE <= 1`). `eval_suite` `hair_edges_bokeh` `Det MAE` improves from `0.521` (`v0.4.0`) to `0.099` (`DetEx 91.1%`). On `microtexture_pores`, `Archival` matches `v0.3.1` (`0.311 / 68.9%` vs `0.310 / 69.0%`), while `Balanced` (`0.648 / 35.2%` vs `0.595 / 40.5%`) and `Compact` (`0.798 / 34.9%` vs `0.593 / 40.8%`) sit above `v0.3.1` because pore pixels mostly lie above `edge_t = 0.30 / 0.22` (still below `Mid`/`Sm` `0.993 / 0.982` on `Compact`).
- **Removed `Top2` adaptive filter selection in favor of strictly isotropic PNG `Average` across all lossy presets:** Eliminates diagonal contour-plateau banding seen on smooth sky gradients under `Top2`/`Paeth`, eliminates the `Balanced > Archival` size inversion on `hair_edges_bokeh` (`81,419 -> 80,961 -> 70,055 B`) and `studio_vignette_1080p` (`287,623 -> 279,337 -> 232,080 B`), removes RGB-dependent filter selection on `q = 1..=35` (tightening semi-transparent alpha independence), and simplifies `src/engine/velvet_lattice.rs` (dropping `FilterMode`, `prescreen_row`, `prescreen_top2_filters`, `row_entropy_cost`, the unused `trial` `RowBuf`, the unreachable `Paeth` cutout-boundary check on `Average`, and unused `allow_parallel` forwarding in `src/engine/mod.rs` / `src/lib.rs`). Trade-off: on pure synthetic smooth 2D gradients, isotropic `Average` produces larger `Archival` outputs with lower PSNR than `v0.4.0`'s `Top2` (`studio_vignette_1080p`: `287,623` vs `181,342 B`, `49.06` vs `51.16 dB`, bias `-0.603` vs `-0.121`), trading bytes for zero diagonal banding.

### Added
- Non-vacuous mask-protection regression test `velvet_lattice_keeps_detail_mask_active_on_all_presets` (`tests/engine_invariants.rs`), monotonic `edge_t > 0.15` / `q_edge == 1` / `mid_t > edge_t` checks across `q = 1..=100`, and a steep-step deep-shadow (`|o - pred| >= 6`, `luma < 45`) sub-test ensuring `q_shadow = 2` is exercised for `|r| >= 3`.

## [0.4.0] - 2026-12-30

### Changed
- **Replaced `VelvetAvg` with `VelvetLattice` (`src/engine/velvet_lattice.rs`):** Moved from continuous mask-scaled deadzone quantization + IGN dithering + 2D leaky error feedback + chroma coupling to shared discrete integer residual lattices that collapse Huffman symbol alphabets while keeping worst-case error strictly bounded and eliminating excess high-frequency grain:
  - **`Archival` (`q = 25`, band `1..=35`):** `2Z` even-residual lattice (`strict MaxE <= 1`) with fast top-2 per-row adaptive PNG filter selection (5-filter SAD pre-screen + running-entropy scoring) and frequency-guided midpoint tie-breaking (`q < 25` keeps details below `edge_t` lossless `q_edge = 1`).
  - **`Balanced` (`q = 50`, band `36..=65`):** `3Z` residual lattice (`strict MaxE <= 1`) with fixed `Average` filtering (`Sub` on row `0`; `q < 50` keeps details below `edge_t` lossless `q_edge = 1`).
  - **`Compact` (`q = 80`, band `66..=100`):** Nested dyadic `4Z ⊂ 2Z` residual lattice (`strict MaxE <= 2`, `dz_smooth = 2.1`, `shadow_luma = 45.0`, `q_shadow = 2`, `freq_tie = true`) with `Average` filtering, tightening mid-textures (`0.30 <= m < mid_t`) and details (`m < 0.30`) strictly to `2Z` (`MaxE <= 1`). In smooth deep shadows (`luma < 45 && m >= mid_t`), `dz_cap = max(max_e, floor(dz_smooth))` suppresses `±2` speckle by allowing `±2 -> 0` deadzone snapping while keeping `|r| >= 3` on `2Z` (`MaxE <= 1` on nonzero shadow lattice steps).
  - Preserved 1D lossless row bypass (`Up`/`Paeth`/`Sub`), degenerate width `<= 1` fallback, strict pinning of `alpha == 0`, `alpha == 255`, hidden RGB under `alpha == 0`, and non-transparent (`a > 0`) RGB bordering `alpha == 0` (`left`, `up`, and `up_left` under `Paeth`). Semi-transparent alpha (`1..=254`) snaps independently onto `2Z` (`base_q.min(2)`, `freq_tie = false`, `clamp(1, 254)`), never reading RGB luminance or shared RGB symbol frequencies.
- **Parallel top-2 pre-screen:** Threaded `allow_parallel` from `src/lib.rs` through `src/engine/mod.rs` into `VelvetLattice::prescreen_top2_filters` (`>= 65,536` pixels when `parallel` is enabled; sequential APIs and batch workers remain strictly single-threaded per image).
- **Tighter quality & compression on `eval_suite`:** `portrait_skin_grain` `Archival` `51.16 dB` (`MaxE 1`, `37.1%` saved), `Balanced` `49.91 dB` (`MaxE 1`, `41.9%`), `Compact` `46.38 dB` (`MaxE 2`, `55.3%`). `microtexture_pores` `Archival` drops from `69,768 -> 60,191 B` (`25.8%` saved, `MaxE 1`), `Compact` `48,035 -> 44,190 B` (`45.6%`, `MaxE 2`). `hair_edges_bokeh` `Archival` drops from `84,567 -> 61,437 B` (`28.3%`, `MaxE 1`).
- **Documented trade-offs:** Because `Balanced` uses fixed `Average` while `Archival` uses adaptive `Top2`, `Balanced` can sit slightly above `Archival` on pure/near-pure smooth gradients (`hair_edges_bokeh`: `63,512` vs `61,437 B`; `studio_vignette_1080p`: `279,337` vs `181,342 B`). On `studio_vignette_1080p`, `Compact`'s `dz_smooth = 2.1` increases lag/shift to `(+0.646, +0.601) px` (`232,080 B`, `43.73 dB`, `MaxE 2`) and `Archival` `Top2` shows `(+0.117, +0.788) px` (`181,342 B`, `51.16 dB`, `MaxE 1`), while `Balanced` achieves `(+0.205, +0.091) px` (`MaxE 1`).

### Removed
- Removed `src/engine/velvet_avg.rs` (`VelvetAvg`, IGN dithering, 2D leaky error feedback, Weber scaling, and chroma-coupled rounding).

## [0.3.1] - 2026-12-28

### Fixed
- **Deep-shadow white-dot regression from lockstep chroma coupling:** Eliminated isolated luminance spikes in smooth dark shadows by combining four mechanisms in `src/engine/velvet_avg.rs`:
  - Smooth luminance (`(luma - 50) / 40`) and mask (`(m - 0.70) / 0.25`) spread-tolerance ramps on `local_couple` (removing both the hard `m == 0.70` gate and lockstep `(R=G=B)` coupling in deep shadows `Y <= 50`).
  - 120°-phase-separated per-channel IGN (`+0`, `+1/3`, `+2/3` on the outer fractional phase for R, G, and B; pairwise correlation `-1/3`, zero simultaneous peaks `> 0.33`) so uncoupled channels cannot spike in lockstep on the same dark pixel.
  - Weber-aware shadow protection (`0.60 + 0.40 * (luma / 55).clamp(0, 1)` scaling `q` and `dz`, plus linear dither amplitude fade across `luma = 0..45`), leaving alpha on un-Weber-scaled base parameters so RGB luminance never leaks into alpha.
  - Tightened `Compact` (`q = 80`) knot to `q_smooth = 4.0`, `dz_smooth = 3.0` (down from `5.0`, `3.5`), lifting `studio_vignette_1080p` `Compact` PSNR `44.13 -> 45.72 dB` and cutting shift `(+0.524, +0.564) -> (+0.299, +0.406) px` (`MaxJ 6 -> 5`) and `portrait_skin_grain` `Compact` PSNR `43.93 -> 44.95 dB` at moderate size trade-off (`studio_vignette_1080p`: `116 KB -> 146 KB`, `52.1%` savings; `microtexture_pores`: `42.1 KB -> 48.0 KB`).

### Added
- **Chunked DEFLATE progress API:** Added `codec::encode_png_from_filtered_with_progress`, `ProgressStage` (`Filter` / `Deflate`), `optimize_raw_pixels_with_stage_progress`, and `optimize_raw_pixels_with_metadata_and_stage_progress` (64 KiB `ZlibEncoder` write chunks) so GUI callers can display continuous progress during slow high-level DEFLATE encodes. Existing API signatures remain unchanged.

## [0.3.0] - 2026-12-28

### Changed
- **Single concave mask curve (`ts = t^2`):** Removed double-smoothstep flattening between `VisualMask` and `VelvetAvg` so sharp edges and textured mid-zones retain stronger protection (`Archival` `hair_edges_bokeh` `DetExact 95.0% -> 97.3%`, `microtexture_pores` `DetMAE 0.476 -> 0.314` / `0.722 -> 0.588` / `0.872 -> 0.648`). Trade-off: `Archival` outputs grow slightly (`microtexture_pores`: `59,616 -> 68,088 B`, savings `26.5% -> 16.1%`; `portrait_skin_grain`: `49,712 -> 50,965 B`).
- **Mask-scaled 2D leaky feedback (`eff_sd = sd_gain * ts^2`):** Raised `Balanced` `sd_gain` to `0.25` (loop DC gain `1.00` in smooth zones, monotonic `0.0 -> 0.0 -> 0.25 -> 0.25 -> 0.25` across `q = 1..=100`, tapering cleanly to `0.0` on edges).
- **Chroma-coupled smooth-zone rounding (`m >= 0.70`, `q >= 26`):** RGB pixels whose residual-space 3-channel L∞ deviation from the mean stays within `couple_spread = 1.25 * (sd_gain / KNOTS[2].sd_gain).clamp(0.0, 1.0)` (ramping from `0.0` at `Archival` to `1.25` LSB at `Balanced`–`Max`, up to `2.50` LSB peak-to-peak) share one quantized RGB residual (sign and magnitude) across `R`, `G`, and `B` while keeping alpha strictly independent. Cuts chromatic speckle and reduces PNG sizes substantially (`studio_vignette_1080p` `Balanced`: `271 KB -> 175 KB` / `42.5%`, `Compact`: `225 KB -> 116 KB` / `61.9%`; `portrait_skin_grain`: `54.1% / 65.3%`; `microtexture_pores`: `42.8% / 48.1%`). Trade-off: `studio_vignette_1080p` `Compact` shift increases from `(+0.407, +0.299)` to `(+0.524, +0.564) px` (`+29%` on X, `+89%` on Y; `MaxJ 5 -> 6`), and `Balanced` vignette PSNR shifts from `48.42` to `46.96 dB` (`Bias -0.441 -> -0.555`, `MaxRowB -0.782 -> -0.940`).
- Updated `README.md` benchmarks, mechanisms, and `Known limitations`, and added chroma-coupling (positive, negative, and `Archival`/`m < 0.70` gating) & alpha-independence tests in `tests/engine_invariants.rs`.

## [0.2.2] - 2026-12-27

### Fixed
- **MSRV 1.85 compatibility:** Replaced `let_chains` expressions (`if let ... && ...`, stabilized in Rust 1.88) in `src/main.rs` with nested `if` blocks so `rust-version = "1.85"` builds cleanly under default (`cli`) features.
- **Read-only (`0o444`) and restrictive-`umask` (`0o222`/`0o777`) xattr preservation:** `write_file_atomic` now creates temp files with owner-write enabled, checks the **temp file's** actual mode via `tmp_file.metadata()` (propagating `set_permissions` errors), applies `user.*` xattrs before restoring exact target permission bits, and warns on `PermissionDenied` from `set_xattr`.
- **Non-regular destination guard & cross-Unix `xattr` TOCTOU fix:** `process_single` and `write_file_atomic` now refuse to overwrite existing non-regular files (FIFOs, sockets, device nodes, directories) in addition to symlinks, and `read_user_xattrs` opens the destination via `O_NOFOLLOW | O_NONBLOCK` (`libc` under Unix-only `cli`) and reads xattrs directly from the verified regular-file descriptor (`FileExt::list_xattr` / `get_xattr`).
- **`metadata::strip_non_color_chunks` hardening:** Added 13-byte `IHDR` validation, `acTL` (APNG) rejection, unknown critical chunk rejection, and replaced the per-chunk `Vec<ChunkSpan>` buffer with a streaming 3-pass scan (zero per-chunk heap amplification against zero-length chunk floods).
- **`OptimizationReport` consistency:** When `!keep_metadata && skip_if_larger && !stripped_any`, populate the attempted pass diagnostics alongside `skipped_larger = true` to match `OptimizationReport` docs.

### Changed
- Expanded `eval_suite` and `README.md` zone-split table to three zones (`Detail < 0.7`, `Transition 0.7..0.99`, `Smooth >= 0.99`), exposing partial protection across textured mid-zones (e.g., `microtexture_pores`: `5.0% / 73.3% / 21.7%`).
- Updated `README.md` `cli` feature summary to note Unix-only `xattr`, and documented `strip_non_color_chunks` post-`IDAT` color-chunk drop and full-slice scan semantics.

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
