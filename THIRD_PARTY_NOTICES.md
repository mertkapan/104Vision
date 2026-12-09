# Third-party technology review

This is a research note, not permission to redistribute SDKs, binaries, shaders, or trained weights. Verify exact version and model terms before adding any component.

## Scope of the workspace license

The Rust workspace declares Apache-2.0 for 104Vision's first-party work; the canonical license text is in the root `LICENSE` file. That declaration does not relicense `ANR-FG-V.B20`, bundled third-party source, model weights, vendor SDKs, or external tools. Their individual terms and redistribution grants remain separate. The ANR copy is excluded from any release until its provenance and permissions are resolved. This note is not yet a complete release bill of materials: transitive Rust/npm packages, FFmpeg build configuration, codecs, and model terms still require a release-specific audit.

## Windows Rust dependency tree

`cargo tree -p vision-desktop -e normal --target x86_64-pc-windows-gnu` currently includes these MPL-2.0 crates through Tauri/WebView dependencies: `option-ext 0.2.0`, `cssparser 0.38.0`, `cssparser-macros 0.7.1`, `dtoa-short 0.3.5`, and `selectors 0.41.0`. A copy of the official MPL-2.0 text is in [`THIRD_PARTY_LICENSES/MPL-2.0.txt`](THIRD_PARTY_LICENSES/MPL-2.0.txt). The app has not been bundled for release; before distributing an executable, retain each upstream notice and make the corresponding covered source available as MPL-2.0 requires. See [Mozilla's MPL 2.0 text](https://www.mozilla.org/MPL/2.0/).

The reproducible [dependency inventory](docs/licenses/dependency-inventory.md) lists 503 third-party Cargo packages across targets, the 295-package Windows runtime graph, and 76 installed named npm packages. Regenerate it with `scripts/update-third-party-inventory.ps1` after dependency changes. This is an inventory snapshot, not a complete notice package: source notices, assets, external FFmpeg/codec builds, and model terms must still be audited for the actual release target.

## External FFmpeg on this development host

The app invokes `ffmpeg` from `PATH` and does not bundle it. The executable detected here is FFmpeg 9.0.2 (Gyan full build); its configuration includes `--enable-gpl` and `--enable-version3`, and `ffmpeg -L` reports GPLv3-or-later. This host binary is not part of 104Vision's release. Any future bundling decision needs a separately licensed, configuration-specific FFmpeg/codec review and the applicable source/notices.

| Technology | Role and fit | License / distribution note |
| --- | --- | --- |
| Anime4K | Shader-based real-time anime enhancement; useful comparison for line art, not general photo SR. | Upstream repository has a license file; preserve per-file headers/notices. |
| FSRCNNX | mpv-oriented GLSL shader derived from FSRCNN; lightweight playback path, narrower scope than a general restoration pipeline. | Confirm the exact shader's header and upstream terms before copying; project/license status is not inferred from the paper. |
| NVIDIA RTX Video SDK | NVIDIA video enhancement SDK; potential proprietary optional backend, not the current wgpu algorithm. | NVIDIA SDK/product terms apply; not a bundled dependency. Availability and hardware support need direct SDK evaluation. |
| AMD FidelityFX FSR | Spatial/temporal game-render upscaling SDK and shader references. | GPUOpen upstream repository is MIT; game render inputs and temporal data do not make it a drop-in video restoration model. |
| Intel XeSS | Game-oriented AI SR/frame-generation SDK. | Current SDK uses Intel Simplified Software License and binary-only redistribution terms; no modification/reverse engineering. Evaluate only via official SDK, not copied implementation. |
| Real-ESRGAN | Learned image/video restoration reference; real content degradation synthesis and trained models. | Code repository BSD-3-Clause. Treat code and weights as separate review items; model provenance/terms must be confirmed before bundling. |
| Real-CUGAN | Learned restoration aimed at anime/illustration; ncnn Vulkan port supports broad vendors. | `realcugan-ncnn-vulkan` repository advertises MIT; still audit bundled ncnn, model files, and upstream Real-CUGAN terms separately. |
| RIFE | Optical-flow-based video frame interpolation research and inference. | Official ECCV2022-RIFE repository license must be checked for the chosen revision/weights; model distribution and runtime dependencies remain separate. |
| libplacebo | GPU video shaders, scaling, anti-ringing and color-aware processing; strongest practical reference for playback pipelines. | LGPL-2.1-or-later. Linking/redistribution obligations apply. |
| mpv | Media player and playback integration reference. | License differs by build: GPLv2+ by default, with an LGPL mode that excludes GPL-only parts. Avoid depending on an unspecified build. |
| ANR-FG-V.B20 | Records game FG/SR/RR render inputs and replays them against game/runtime DLLs; not a conventional-video API. | The supplied copy has no root license or runtime package. Do not modify/rebundle its proprietary components or represent it as 104Vision technology. |

Sources (upstream):

- [Anime4K](https://github.com/bloc97/Anime4K)
- [FSRCNNX shader reference](https://github.com/igv/FSRCNN-TensorFlow)
- [NVIDIA RTX Video SDK](https://developer.nvidia.com/rtx-video-sdk)
- [AMD FidelityFX FSR](https://github.com/GPUOpen-Effects/FidelityFX-FSR)
- [Intel XeSS SDK license](https://github.com/intel/xess/blob/main/LICENSE.txt)
- [Real-ESRGAN license](https://github.com/xinntao/Real-ESRGAN/blob/master/LICENSE)
- [Real-CUGAN ncnn Vulkan](https://github.com/nihui/realcugan-ncnn-vulkan)
- [RIFE](https://github.com/hzwer/ECCV2022-RIFE)
- [libplacebo](https://github.com/haasn/libplacebo)
- [mpv copyright and build licensing](https://github.com/mpv-player/mpv/blob/master/Copyright)
