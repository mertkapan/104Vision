# Experimental frame interpolation baseline

## Current prototype

`crates/vision-fg` contains an opt-in experimental CPU motion-compensated interpolation path in desktop video processing. It converts two same-size sRGB RGBA frames to a luma proxy with a 512-pixel longest-side cap, estimates forward and backward displacement with local block matching, warps each frame toward the requested intermediate time, and blends in linear light using premultiplied alpha. It accepts the shared cancellation token and checks it during proxy creation, motion search, and output rows. It has no model weights or external runtime and is not presented as a production-quality frame-generation model.

If mean absolute difference between the bounded luma frames is at least `0.22`, the module marks a likely scene cut and returns the nearer source frame without blending. This avoids synthesizing a double exposure across a hard cut; it does not add an extra unique image at that point.

## Verification

Six synthetic unit tests cover identical frames, a translated bright rectangle, a black-to-white scene cut, invalid dimensions/time fractions, cancellation, and the sRGB transfer lookup error (below 4e-6 over 100,001 test points). A media integration test processes a five-frame 5 FPS moving-shape clip into ten 10 FPS frames, verifies audio stream-copy and output duration, and confirms that motion-compensated frames were used. The translation test verifies lower pixel MSE against the known halfway-position rectangle than a direct crossfade. These tests establish behavior on controlled inputs only.

The `vision-fg-benchmark` executable streams a source video through FFmpeg, holds out every odd frame, synthesizes its midpoint from the even neighbors, and compares against direct sRGB crossfade. It reports mean RGB PSNR, non-overlapping 11×11 box SSIM per channel (the same declared variant as the SR corpus), and elapsed time per midpoint. This checks temporal interpolation at source spatial resolution; it does not upscale, encode output, model real-time scheduling, or measure subjective artifacts.

Two licensed source checks were run in release mode on Windows x64:

| Source (held-out odd frames) | Samples | Method | Mean PSNR | Mean SSIM-box11 | ms / midpoint |
|---|---:|---|---:|---:|---:|
| Big Buck Bunny bird clip, CC BY 3.0, 1280×720, 24 FPS | 88 | sRGB crossfade | 35.9444 dB | 0.964749 | 4.26 |
| | | 104Vision block motion | 36.3503 dB | 0.961404 | 23.47 |
| Pedestrian area, CC0, 1920×1080, 25 FPS | 187 | sRGB crossfade | 26.2878 dB | 0.857379 | 9.62 |
| | | 104Vision block motion | 26.9201 dB | 0.865583 | 50.21 |

The pedestrian clip improved both metrics; the animation clip improved PSNR while SSIM favored crossfade. This is mixed evidence, not a general quality claim. The final LUT + Rayon implementation measures about 19.9 synthesized frames/s at 1080p and 42.6/s at 720p before decoding, SR/NR/DR, or encoding. It misses 25 FPS at 1080p, so real-time processing is not established. These metrics only score held-out frames: they do not establish perceptual motion quality, flicker, ghosting over longer sequences, subtitle deformation, or occlusion stability.

Reproduce from the workspace root (the benchmark refuses to overwrite reports):

```powershell
cargo +stable-x86_64-pc-windows-gnu run --release -p vision-fg-benchmark --target x86_64-pc-windows-gnu -- target/licensed-video-corpus/Big_Buck_Bunny_8_seconds_bird_clip.ogv target/licensed-video-corpus/eval-bunny/framegen-report.json
cargo +stable-x86_64-pc-windows-gnu run --release -p vision-fg-benchmark --target x86_64-pc-windows-gnu -- target/licensed-video-corpus/Video_Codec_Test_pedestrian_area_1080p25.y4m.webm target/licensed-video-corpus/eval-pedestrian/framegen-report.json
```

## Limits and next work

- Local search is limited to ±6 pixels in the bounded proxy; large or fast motion can exceed its search range.
- One block vector per local patch is weak around occlusion boundaries, deforming objects, thin lines, subtitles, film grain, and repeated textures.
- The global scene-change threshold is heuristic and can misclassify flashes or low-contrast cuts.
- The implementation is synchronous CPU work; held-out-frame throughput is measured, but peak memory, longer-term temporal consistency, and perceptual video-quality results remain open.
- The output remains CFR and does not preserve VFR timestamps. The optional desktop control doubles the probed frame rate (up to 120 FPS source) but does not yet include a real-time budget or adaptive performance policy.

Before integration, compare against crossfade and a licensed RIFE reference on licensed live-action/anime clips; measure runtime, peak memory, scene-cut false positives, motion-compensation error, and temporal artifacts. Keep ANR out of this ordinary-video path unless a compatible, licensed API is provided.
