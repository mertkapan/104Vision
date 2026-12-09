# Licensed SR reference corpus

The acquisition script downloads the original Commons files into a timestamped directory under `target/`, verifies the declared CC BY-SA license, author text, dimensions, byte count, and 20 MP benchmark limit, and records SHA-256 hashes in `manifest.json`. The images stay outside the application source and are not bundled in releases. Use the resulting folder with `scripts/run-sr-corpus.ps1`.

## Selected references

| Class | File | Attribution | Size | License/source |
| --- | --- | --- | --- | --- |
| Photo | `photo-mountain-sri-lanka.jpg` | Mohamed Nusrath | 4032×3024 | [CC BY-SA 4.0, Wikimedia Commons](https://commons.wikimedia.org/wiki/File:IMG_landscape.jpg) |
| Photo | `photo-village-india.jpg` | PRAVEEN PL | 4096×2304 | [CC BY-SA 4.0, Wikimedia Commons](https://commons.wikimedia.org/wiki/File:Image_landscape.jpg) |
| Photo | `photo-jakarta.jpg` | anindya.sasri | 4896×3264 | [CC BY-SA 4.0, Wikimedia Commons](https://commons.wikimedia.org/wiki/File:A_cleary_landscape.jpg) |
| Anime illustration | `anime-beach-niabot.jpg` | Niabot | 2200×3200 | [CC BY-SA 3.0, Wikimedia Commons](https://commons.wikimedia.org/wiki/File:Anime_girl_at_beach.jpg) |
| Anime illustration | `anime-portrait-g-guytolu.jpg` | G guytolu | 774×1032 | [CC BY-SA 4.0, Wikimedia Commons](https://commons.wikimedia.org/wiki/File:Anime1.jpg) |
| Anime illustration | `anime-pencil-noukayami.jpg` | Noukayami | 2368×1332 | [CC BY-SA 4.0, Wikimedia Commons](https://commons.wikimedia.org/wiki/File:Pencil_Art_referenced_from_anime.jpg) |

These references are an initial small validation set, not a statistically representative corpus or a product comparison. User-submitted files may have separate personality, privacy, or copyright considerations; the benchmark does not upload or redistribute them.

## Acquisition and measurement status

On 2026-12-09, all six references were acquired into `target/sr-reference-corpus-20261209/`. The acquisition manifest verifies the declared CC BY-SA license, author, dimensions, byte count, and SHA-256 for each image. The dataset contains 3 photographs and 3 anime illustrations, occupies 12,700,790 bytes, and remains outside application source and release bundles. `fetch-sr-reference-corpus.ps1` can resume a partial acquisition with `-Resume`; it verifies saved hashes and honors Wikimedia's `Retry-After` header for HTTP 429 responses.

The six-image set was benchmarked at 2× with three measured repetitions per method on Windows x64, Intel CPU, NVIDIA GeForce RTX 2050/Vulkan. The first run, before caching the GPU pipeline, is in `target/sr-corpus-results-20261209/`. After caching the shader module, bind-group layout, and compute pipeline in `GpuContext`, two fresh corpus runs were measured; their per-image outputs are in `target/sr-corpus-results-20261209-gpucache/` and `target/sr-corpus-results-20261209-gpucache-repeat2/`. Values below are medians across the 12 per-image medians (six references × two post-cache runs) and their per-image metrics, not pooled-pixel metrics:

| Method | Backend | Median time (ms) | Median PSNR (dB) | Median SSIM-box11 |
| --- | --- | ---: | ---: | ---: |
| Bicubic | CPU | 43.70 | 35.8441 | 0.96024 |
| Lanczos3 | CPU | 45.08 | 36.3749 | 0.96432 |
| EdgeAdaptive | CPU | 130.83 | 35.9805 | 0.96152 |
| Catmull–Rom | wgpu | 93.72 | 35.8441 | 0.96024 |
| EdgeAdaptive | wgpu | 93.59 | 36.0318 | 0.96270 |

On this host, wgpu EdgeAdaptive was faster than CPU EdgeAdaptive in the aggregated runs, while wgpu Catmull–Rom remained slower than CPU Bicubic and Lanczos3. The GPU timing includes per-call texture/buffer and bind-group setup, input conversion/upload, compute, readback, and mapping; shader/pipeline creation has moved to one-time context initialization. Pipeline caching preserved the reported output metrics. The first pre-cache corpus run measured about 101 ms for both GPU paths; two post-cache runs aggregated to about 94 ms. CPU timings also fell between runs, so environmental variation prevents attributing that entire difference to caching. Lanczos3 had the highest median reference scores because the benchmark synthesizes its low-resolution input using Lanczos3 downsampling. These measurements do not establish general GPU performance, quality on naturally degraded inputs, or superiority over learned methods.

The corpus improves coverage to three images per content class but remains small and visually narrow. It has no live-action video, temporal metric, natural low-resolution ground truth, or neural/model comparison. A representative photo/anime/video quality study and end-to-end NR→SR→DR measurements remain open.

To acquire a fresh timestamped copy:

```powershell
.\scripts\fetch-sr-reference-corpus.ps1
```

To resume the current partial directory, pass its path and `-Resume`:

```powershell
.\scripts\fetch-sr-reference-corpus.ps1 .\target\sr-reference-corpus-<timestamp> -Resume
```

To rerun the benchmark against a complete corpus, use a new output directory:

```powershell
cargo +stable-x86_64-pc-windows-gnu build --release -p vision-sr-quality --target x86_64-pc-windows-gnu
.\scripts\run-sr-corpus.ps1 .\target\sr-reference-corpus-<timestamp> .\target\sr-corpus-results [2] [3]
```
