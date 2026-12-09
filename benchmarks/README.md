# 104Vision benchmark tools

## SR reference-image quality benchmark

`sr-quality` creates a deterministic low-resolution input by downsampling a real high-resolution reference with Lanczos3, runs CPU Bicubic, Lanczos3 and EdgeAdaptive plus the actual `wgpu` Catmull–Rom and EdgeAdaptive compute paths back to the reference dimensions, and writes each output plus `report.json` and `report.csv`. GPU runs are included when an adapter initializes; otherwise the report records the unavailable condition.

Run from the repository root:

```powershell
cargo run --release -p vision-sr-quality -- path\to\reference.png target\sr-run [2] [3]
```

The output directory must not already exist. Reference dimensions are limited to 20 megapixels. Each method receives one untimed warm-up and is measured 3 times by default (1–10); JSON/CSV contain the median and every sample plus OS, architecture, logical thread count, and the available Windows CPU identifier. GPU adapter details and one-time context initialization duration are recorded separately. `GpuContext` creates its WGSL module, bind-group layout, and compute pipeline once per context and reuses them. GPU per-call timing still includes texture/buffer and bind-group creation, host/GPU conversion and upload, compute, readback, and mapping; it is not a shader-only timing. PSNR is computed over RGB pixel values; exact matches serialize as `null` PSNR. The reported `ssim_box11` is documented in the report as a non-overlapping, up-to-11×11 box-window SSIM variant, not canonical Gaussian-window SSIM. Results only compare the tested methods against the chosen reference and degradation pipeline. They do not establish superiority over unrelated products or models.

The GPU path uses the same degraded input, target dimensions, output scoring, and repeated warmed calls. A supplied-logo smoke run on Windows x64 with an NVIDIA GeForce RTX 2050/Vulkan (627×627 → 1254×1254, 3 measured runs) recorded CPU Bicubic at 7.9 ms / 36.365 dB PSNR / 0.98836 SSIM-box11; CPU EdgeAdaptive at 27.1 ms / 36.715 dB / 0.98902; GPU Catmull–Rom at 16.4 ms / 36.365 dB / 0.98836; and GPU EdgeAdaptive at 16.0 ms / 36.930 dB / 0.98912. Context creation was 391 ms. This is a tooling smoke result on one logo, not a representative image-quality or GPU-speed claim; a photographic/anime corpus remains necessary.

`scripts/run-sr-corpus.ps1` runs this benchmark against up to 100 locally supplied reference images (PNG, JPEG, WebP, BMP, or TIFF), saving each full report/output and corpus-level JSON/CSV medians. Build the Windows release executable first. Aggregate fields are medians of per-image medians/metrics, not pooled-pixel scores, and remain scoped to the supplied references. The script intentionally does not download images or infer dataset licenses. GPU decode/encode, LPIPS, VMAF, and temporal/video quality experiments remain separate roadmap work.

## Frame interpolation

`vision-fg-benchmark` streams a licensed test clip, holds every odd frame out, and compares the experimental midpoint estimator with sRGB crossfade. Source attributions, metrics, commands, and scoped results are documented in [`../docs/research/frame-interpolation.md`](../docs/research/frame-interpolation.md).
