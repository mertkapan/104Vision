# Architecture and technical plan

## WebView codec fallback and live frame stream

The live preview first samples video decoded by the Windows WebView. If that decoder rejects a source, the desktop switches to an on-demand FFmpeg frame stream: FFmpeg decodes locally, scales SDR preview frames to at most 1280×720 and sends JPEGs through Tauri events. The UI applies the same small WebGL preview shader to every received frame. FFmpeg is limited to two decoder threads; the frame channel holds at most two frames and supports process cancellation. The source is never rewritten. Audio, seeking during a running segment, HDR color management, cadence under slow hardware, and quality/performance across real files remain limitations to evaluate. HDR processing stays blocked until color management exists.

## Direction

The existing Rust crates already contain CPU spatial resize methods, a WGSL `wgpu` compute path, content heuristics, FFprobe probing, and FFmpeg frame extraction. Keep these as the engine. Add a Tauri v2 shell with a React/TypeScript frontend and a narrow command API. Do not add ONNX Runtime, DirectML, model weights, or a second GPU API before a concrete model/backend needs them.

## UI design tokens and layout

- Deep navy `#080D1C`, panel navy `#11182B`, raised panel `#19223A`.
- Brand violet `#7654F6`, electric blue `#398BFF`, cyan `#13C9E8`, body text `#E8ECF7`, muted text `#A4ADC4`.
- Keep the locally supplied source `logo.png` unchanged. Its app-ready transparent emblem variants are stored under `apps/desktop/public` and the Tauri icon tree; the original source image is intentionally not part of the public source checkout.
- Left navigation rail, spacious content header, upload/settings workspace beside a real preview/comparison pane, hardware status anchored to the rail. Collapse into a single column on narrow windows.
- Use system UI typography with clear sentence-case Turkish labels, visible focus rings, and reduced-motion support. Keep progress/results tied to actual work.

## Runtime boundaries

- Rust owns decoding, file validation, image analysis, profile selection, CPU/GPU processing, and export.
- Tauri commands return typed results/errors. Never accept arbitrary shell fragments or execute user URLs.
- Frontend holds selection and presentation state only. Use a temporary cache for processed previews; export through an explicit save dialog.
- Use `vision-media`/FFprobe to analyze videos and extract an actual frame. The current v1 streams decoded frames through the NR→SR→DR pipeline, reassigns the source presentation timestamps, and exports MKV while copying compatible audio/subtitle streams. A 6-frame VFR fixture with a nonzero stream start validates timestamp retention; wider format/codec coverage remains open. The optional experimental CPU block-motion mode doubles CFR output rate and rejects detected VFR input; it has synthetic fixture coverage only, not real-clip quality validation. Keep HDR processing blocked until a color-managed path exists.
- For images, use the real existing CPU engine when no suitable wgpu adapter is available or the GPU path errors. Report the actual backend used.
- Target 2160-pixel height only when the input is smaller; preserve aspect ratio. Never downscale a source in an operation labeled upscale.
- Desktop high-quality processing requests a 2160-pixel target height; a shared output-dimension helper reduces only the requested target for extreme aspect ratios so output remains inside 20 MP. The CLI retains its adaptive target. This controls output dimensions and compute cost; it does not imply detail recovery.
- No default 2048 MB VRAM estimate. If a reliable source is unavailable, report unavailable and use conservative CPU-safe profile limits.

## Risks and response

- 8 GB host RAM and a 4 GB-class mobile RTX make full-resolution f32 intermediates expensive. Bound decoded dimensions/pixels and avoid loading videos into memory.
- `Rgba32Float` storage/dispatch support can vary. Catch a real GPU failure and fall back to CPU; keep adapter discovery truthful.
- Image crate decoding does not preserve all source metadata/HDR. Do not imply HDR or metadata preservation until implemented.
- FFmpeg installation is external on this host. Probe its real availability and show the exact unsupported condition.
- Tauri app packaging requires Windows WebView2 and native build tools; distinguish app compilation from frontend preview.
- The copied ANR tree's `README.md` describes a game capture DLL/OptiScaler workflow. It records D3D12/Vulkan game textures and parameters, including motion/depth inputs; it does not provide an ordinary-video interpolation API. No root `LICENSE` or releasable runtime exists in this copy. Keep ANR out of the app pending authorized terms and a compatible interface.
- The live player applies a display-sized WebGL2 shader to frames from the local WebView decoder. For codecs WebView rejects, Rust starts an on-demand FFmpeg stream, capped at 1280×720, two decoder threads, and a two-frame queue; it sends MJPEG at `-q:v 3` over Tauri events, where the same shader renders frames. The shader performs Catmull–Rom bicubic resampling, mild flat-area chroma smoothing, and locally clamped edge detail correction. A 2.1 MP display-canvas bound limits GPU storage. Real Windows runtime verification passed on a synthetic five-second MPEG-4 fixture at a measured 24 FPS; two licensed clips were used to compare JPEG q:v 5/3/2 transfer size and codec similarity before choosing q:v 3. Real-footage shader quality and sustained cadence remain unverified. This preview is separate from the full-resolution Rust/FFmpeg offline render and does not call its NR→SR→DR engine.
- A post-process capture stage runs after a game's render workload; it cannot reduce the GPU work already spent by that game. A game FPS path needs a supported engine/vendor integration that can lower internal render resolution or insert an upscaler into the render pipeline. The local ANR package's license/runtime status and game-specific inputs are unresolved, so no injection or hook was added.

## Discovery observations

- Host: Windows x64, 8.26 GB system RAM, NVIDIA GeForce RTX 2050 plus Intel UHD Graphics. WMI reports driver versions; WMI adapter memory is not treated as usable VRAM. Validate adapter data via `wgpu` at runtime.
- Toolchain found: Rust 1.100, Cargo 1.100, Node 24.18, npm 11.17, FFmpeg/FFprobe 9.0.2. Bazel and native build-tool availability still need verification.
- Existing package metadata says Apache-2.0, but a root license file is absent. Do not publish until the project owner confirms the intended grant and a complete notice file is added.
