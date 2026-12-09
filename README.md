# 104Vision

104Vision is a local-first media enhancement project. The current desktop prototype applies conventional NR, spatial resampling, and detail refinement to images and video frames; it is not an AI model and does not recreate lost source detail. Desktop photos and the high-quality video render target 2160 pixels in height when the source is smaller, preserve aspect ratio, and remain within the 20 MP output budget. This is a spatial resize target, not a 4K quality guarantee. Local video is streamed through the real FFmpeg frame pipeline and exported as MKV with source frame timestamps preserved to the muxer's millisecond resolution on the verified host. Desktop processing rechecks content and noise about once per second, requires three consecutive matching samples before a material profile update, and blends numeric controls over about half a second. An opt-in experimental CPU block-motion mode adds midpoint frames and exports CFR at 2× only for constant-rate sources; it has synthetic-fixture coverage but no real-clip quality validation.

## Current prototype

The desktop app is under `apps/desktop`. It uses Tauri v2, React/TypeScript, Rust, `wgpu`, and the existing image/media crates. FFmpeg and FFprobe are external tools and must be available on `PATH` for video analysis, processing, and preview. On Windows, source/result video playback uses a scoped local asset path and depends on WebView codec support. If WebView cannot decode a local source, an experimental fallback streams FFmpeg-decoded JPEG frames over Tauri and applies a bounded WebGL2 display shader; this preview has no audio and is separate from the high-quality Rust/FFmpeg render that exports MKV. YouTube links open only the official player. HDR video processing is deliberately blocked until color management exists. Images and video stay local, inputs are bounded, and exports go to a user-selected destination. See [project folder analysis](docs/project-audit.md) for a component inventory and limitations.

## Development

```powershell
cd apps/desktop
npm install
$env:RUSTUP_TOOLCHAIN = "stable-x86_64-pc-windows-gnu"
npm run tauri dev -- --target x86_64-pc-windows-gnu
```

On this Windows development machine, the GNU Rust toolchain is installed and the MSVC linker (`link.exe`) is not. The explicit toolchain and target above were used to build and launch the desktop app. In an environment with the MSVC C++ build tools installed, use its configured Rust toolchain and target instead.

Rust engine checks:

```powershell
cargo +stable-x86_64-pc-windows-gnu test --workspace --target x86_64-pc-windows-gnu
cargo +stable-x86_64-pc-windows-gnu clippy --workspace --all-targets --target x86_64-pc-windows-gnu
```

See [`ROADMAP.md`](ROADMAP.md), [`AGENTS.md`](AGENTS.md), [architecture decisions](docs/architecture/decisions.md), [security notes](SECURITY.md), and [third-party review](THIRD_PARTY_NOTICES.md).

Workspace packages declare Apache-2.0, with the standard license text in [`LICENSE`](LICENSE). Confirm copyright authority and finish the dependency, external FFmpeg, and model/runtime license audit before distributing a release.
## CPU SR quality experiment

Use a real high-resolution reference to compare the current spatial SR methods and save PNG/JSON/CSV results:

```powershell
cargo +stable-x86_64-pc-windows-gnu run --release -p vision-sr-quality --target x86_64-pc-windows-gnu -- path\to\reference.png target\sr-run [2] [3]
```

The output folder must not exist. Read `benchmarks/README.md` for the degradation and metric definitions; this tool does not measure GPU throughput or establish comparisons to external products.

For a folder of licensed photo/anime references, first build the benchmark and then run the Windows corpus aggregator:

```powershell
cargo +stable-x86_64-pc-windows-gnu build --release -p vision-sr-quality --target x86_64-pc-windows-gnu
.\scripts\run-sr-corpus.ps1 .\path\to\licensed-references .\target\sr-corpus [2] [3]
```

It runs the same per-image CPU/GPU benchmark for each supported reference and writes per-image output folders plus aggregate JSON/CSV reports. The aggregate is a median across per-image results, not a pooled-pixel metric. Use references whose terms permit local benchmarking; no benchmark images are bundled.

The initial six-image Commons photo/anime reference set, per-image reports, aggregate measurements, and limitations are documented in [`benchmarks/reference-corpus/README.md`](benchmarks/reference-corpus/README.md). The downloader checks attribution and license metadata, verifies SHA-256 on resume, and stores images under `target/` only.

Three licensed real-video excerpts (an urban time-lapse, a stylized animation, and a pedestrian scene) have been compared against FFmpeg bicubic baselines. On the pedestrian clip, three repeated RTX 2050/Vulkan and CPU runs had nearly equal output-pixel throughput after reusing per-frame GPU resources; all small-sample measurements and their limitations are documented in [`benchmarks/reference-video/README.md`](benchmarks/reference-video/README.md). Media remains under `target/` and is not bundled.

## Local CLI

The standalone `104vision` CLI uses the same Rust frame engine as the desktop app. It supports local image and video processing, video metadata probing, and FFmpeg/FFprobe status:

```powershell
cargo +stable-x86_64-pc-windows-gnu run -p vision-cli --target x86_64-pc-windows-gnu -- process-image input.png output.png
cargo +stable-x86_64-pc-windows-gnu run -p vision-cli --target x86_64-pc-windows-gnu -- process-image input.jpg output.png --cpu
cargo +stable-x86_64-pc-windows-gnu run -p vision-cli --target x86_64-pc-windows-gnu -- process-video input.mkv output.mkv
cargo +stable-x86_64-pc-windows-gnu run -p vision-cli --target x86_64-pc-windows-gnu -- process-video input.mp4 output.mkv --cpu
cargo +stable-x86_64-pc-windows-gnu run -p vision-cli --target x86_64-pc-windows-gnu -- process-video input.mp4 interpolated.mkv --frame-generation
cargo +stable-x86_64-pc-windows-gnu run -p vision-cli --target x86_64-pc-windows-gnu -- probe-video input.mkv
cargo +stable-x86_64-pc-windows-gnu run -p vision-cli --target x86_64-pc-windows-gnu -- tools
```

Image processing selects an adaptive profile and writes a JSON result to stdout. Inputs and outputs are limited to 20 MP; the destination must be a new `.png` path. Video processing writes a new `.mkv`, copies compatible audio and subtitle streams, reports progress to stderr, and prints a JSON result to stdout, including mean per-frame NR/SR/DR and total engine wall times. The CLI and desktop share scene/noise profile tracking: they reanalyze about once per second, debounce updates over three matching samples, and blend numeric controls over about half a second. It accepts input files up to 100 GB and frames up to 20 MP. `--cpu` skips GPU initialization. `--frame-generation` enables experimental CPU interpolation for constant-frame-rate sources up to 120 FPS. Press Ctrl+C to cancel video work; partial output is removed. HDR input is rejected because HDR processing is not implemented.

## Rust host SDK

Applications that own their playback or render loop can pass decoded RGBA frames through [`vision-sdk`](crates/vision-sdk) and present the returned frame themselves. The host chooses the output height, supplies representative startup samples, and keeps control of pacing, presentation, cancellation, and audio sync. The optional wgpu context falls back to the shared CPU engine when unavailable. See the [integration guide](docs/integrations/rust-sdk.md).

This first integration surface is Rust-only and processes host-supplied CPU RGBA frames. It does not inject into other processes, expose a C ABI, share renderer textures, or claim improved game FPS. Those integration paths need separate APIs and end-to-end measurements.
