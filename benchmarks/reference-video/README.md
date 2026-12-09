# Licensed video reference check

Last run: 2026-12-09 on Windows x64, FFmpeg 9.0.2. These are three real-video smoke benchmarks, not a representative quality study.

## Source and attribution

- File: [City street time lapse.webm](https://commons.wikimedia.org/wiki/File:City_street_time_lapse.webm)
- Author credited on Commons: Editor (YouTube channel `Editor`)
- License: [Creative Commons Attribution 3.0 Unported](https://creativecommons.org/licenses/by/3.0/)
- Source properties: 1,920×1,080, 23.118 seconds, VP8/Vorbis, 17,077,798 bytes.
- Downloaded SHA-256: `3143237288FC9479B936BCE326EAC1F9C9C212D35826045F06F680514464580A`
- The downloaded video and all derivatives are under `target/licensed-video-corpus/`; they are not committed or bundled. The tested excerpt was resized, encoded, and processed.

Attribution for any redistribution of the excerpt or derivatives: “Editor, *City street time lapse.webm*, via Wikimedia Commons, CC BY 3.0; resized to 640×360, re-encoded, and processed with 104Vision.”

## Method

The first five seconds were downscaled from the original to 640×360 using FFmpeg bicubic scaling, then encoded as H.264 CRF 32 with Opus audio. That low-resolution clip was processed with the release CLI in CPU mode to 1,920×1,080. The baseline was the same low-resolution clip enlarged with FFmpeg bicubic scaling and encoded as H.264 CRF 18. Both outputs were compared against the corresponding first five seconds of the original 1080p clip. PSNR and SSIM were run separately so each filter consumed the same 150 aligned frames without filter fan-out.

The reproducible Windows commands used were:

```powershell
ffmpeg -y -v error -i target/licensed-video-corpus/City_street_time_lapse.webm -t 5 -vf "scale=640:360:flags=bicubic" -c:v libx264 -preset ultrafast -crf 32 -c:a libopus target/licensed-video-corpus/eval/city-lowres.mkv
cargo +stable-x86_64-pc-windows-gnu run --release -p vision-cli --target x86_64-pc-windows-gnu -- process-video target/licensed-video-corpus/eval/city-lowres.mkv target/licensed-video-corpus/eval/city-104vision.mkv --cpu
ffmpeg -y -v error -i target/licensed-video-corpus/eval/city-lowres.mkv -vf "scale=1920:1080:flags=bicubic" -an -c:v libx264 -preset medium -crf 18 target/licensed-video-corpus/eval/city-bicubic-baseline.mkv
ffmpeg -i target/licensed-video-corpus/City_street_time_lapse.webm -i target/licensed-video-corpus/eval/city-bicubic-baseline.mkv -lavfi ssim -t 5 -f null NUL
ffmpeg -i target/licensed-video-corpus/City_street_time_lapse.webm -i target/licensed-video-corpus/eval/city-104vision.mkv -lavfi ssim -t 5 -f null NUL
ffmpeg -i target/licensed-video-corpus/City_street_time_lapse.webm -i target/licensed-video-corpus/eval/city-bicubic-baseline.mkv -lavfi psnr -t 5 -f null NUL
ffmpeg -i target/licensed-video-corpus/City_street_time_lapse.webm -i target/licensed-video-corpus/eval/city-104vision.mkv -lavfi psnr -t 5 -f null NUL
```

## Observed results

| Result | Bicubic baseline | 104Vision CPU |
| --- | ---: | ---: |
| Output | 1,920×1,080, 150 frames, 30 FPS | 1,920×1,080, 150 frames, 30 FPS |
| PSNR average (dB) | 29.0892 | 29.1113 |
| FFmpeg SSIM All | 0.837620 | 0.845227 |
| Processing time | — | 14.14 s; 10.61 processed frames/s |

The 104Vision output gained 0.0221 dB PSNR and 0.0076 SSIM All over this bicubic baseline on this excerpt. The difference is small and does not establish a general quality improvement. The output duration was 5.011 seconds and compatible Opus audio was retained.

## Limitations

This is one urban time-lapse excerpt, not a broad video set. The downscaled input is synthetically derived from the same source, and the metrics do not measure temporal consistency, perceived sharpness, motion artifacts, or performance on naturally degraded footage. No neural model or other commercial product was compared.

This source also exposed an FFprobe quirk: its stream reports `avg_frame_rate=1000/1` but `r_frame_rate=30/1`. `vision-media` now rejects implausible rates above 240 FPS and falls back to the nominal rate; a regression test covers this case. FFprobe counted 150 frames in the processed excerpt and reported 30 FPS.

## Live fallback JPEG quality and transfer size

The SDR WebView fallback decodes local video to a bounded display frame and sends each JPEG through Tauri. The live stream uses FFmpeg MJPEG `-q:v 3` (lower numbers are higher quality). Before changing the prior `-q:v 5` setting, three quality settings were compared against a bicubic-scaled source reference on the first five seconds of the pedestrian clip, at 1,280×720 / 25 FPS. The encoded stream size is the full five-second concatenated JPEG stream; bitrate is a derived local IPC payload estimate before base64 encoding and event overhead.

| MJPEG q:v | Stream bytes | Approx. video payload | SSIM All | PSNR average |
| ---: | ---: | ---: | ---: | ---: |
| 5 | 8,371,780 | 13.39 Mbit/s | 0.978013 | 41.368 dB |
| 3 | 11,587,002 | 18.54 Mbit/s | 0.985807 | 42.821 dB |
| 2 | 15,430,921 | 24.69 Mbit/s | 0.991263 | 43.791 dB |

An equivalent five-second sample from the licensed Big Buck Bunny animation changed from 5,534,092 bytes / 8.85 Mbit/s / 0.920176 SSIM at q:v 5 to 7,054,377 bytes / 11.29 Mbit/s / 0.920883 SSIM at q:v 3. The live fallback now uses q:v 3 as a compromise: this improves JPEG similarity for the detailed live-action sample at about 38% more JPEG payload, while the animation sample showed only a small metric change. These are two short clips and codec-level comparisons; they do not measure shader output, perceived detail, total IPC overhead, sustained playback cadence, or natural low-resolution enhancement quality.

Reproduction uses the CC0 pedestrian and CC BY 3.0 Big Buck Bunny source files listed above. For each q:v value, run the application-equivalent `scale=1280:720:force_original_aspect_ratio=decrease:force_divisible_by=2,fps=25` / `mjpeg` `image2pipe` FFmpeg path for five seconds. Compare each concatenated JPEG stream with the same clip scaled to 1,280×720 using FFmpeg `ssim` and `psnr`. Five-second MJPEG streams and logs were kept under `target/` only.

## Animated reference: Big Buck Bunny

- File: [Big Buck Bunny 8 seconds bird clip.ogv](https://commons.wikimedia.org/wiki/File:Big_Buck_Bunny_8_seconds_bird_clip.ogv)
- Creator/attribution required by the source page: “(c) copyright Blender Foundation | www.bigbuckbunny.org”.
- License: [Creative Commons Attribution 3.0 Unported](https://creativecommons.org/licenses/by/3.0/). The source page permits adaptations under CC BY 3.0 and requests attribution plus an indication of changes.
- Source properties: Theora/Vorbis, 1,280×720, approximately 7.34 seconds; local source SHA-256 `1A86A4AF685A5285D593B7D3EE9D8E23F3C63C5BA3F86BD191C97157C12A237A`.
- Source and derivatives remain under `target/licensed-video-corpus/` and are not bundled.

The uploaded Ogg clip has a nonzero start time. The eval normalizes the presentation timeline by frame number at 24 FPS, preserving all 177 frames. A 640×360 H.264 CRF 32 input was derived from the clip; the normalized 720p reference was encoded at CRF 18. The CLI processed the 640×360 input on CPU to 1,920×1,080, selected `animasyon`, and reported the measured analysis features in its JSON output. For a same-resolution metric comparison, the 104Vision result was bicubic-resized back to 1,280×720. The baseline directly bicubic-resized the 640×360 input to 1,280×720. Each was H.264 CRF 18 and scored against the same 177-frame normalized reference. This compares two differently sized processing paths after resampling and is a limited smoke check, not a controlled perceptual study.

Reproduction commands (PowerShell, from the workspace root):

```powershell
ffmpeg -y -v error -i target/licensed-video-corpus/Big_Buck_Bunny_8_seconds_bird_clip.ogv -map 0:v:0 -an -vf "setpts=N/(24*TB),scale=640:360:flags=bicubic" -fps_mode cfr -r 24 -c:v libx264 -preset ultrafast -crf 32 target/licensed-video-corpus/eval-bunny/bunny-lowres-resetpts.mkv
ffmpeg -y -v error -i target/licensed-video-corpus/Big_Buck_Bunny_8_seconds_bird_clip.ogv -map 0:v:0 -an -vf "setpts=N/(24*TB)" -fps_mode cfr -r 24 -c:v libx264 -preset medium -crf 18 target/licensed-video-corpus/eval-bunny/bunny-reference-720p.mkv
cargo +stable-x86_64-pc-windows-gnu run --release -p vision-cli --target x86_64-pc-windows-gnu -- process-video target/licensed-video-corpus/eval-bunny/bunny-lowres-resetpts.mkv target/licensed-video-corpus/eval-bunny/bunny-104vision-verified.mkv --cpu
ffmpeg -y -v error -i target/licensed-video-corpus/eval-bunny/bunny-lowres-resetpts.mkv -vf "scale=1280:720:flags=bicubic" -fps_mode cfr -r 24 -c:v libx264 -preset medium -crf 18 -an target/licensed-video-corpus/eval-bunny/bunny-bicubic-baseline720.mkv
ffmpeg -y -v error -i target/licensed-video-corpus/eval-bunny/bunny-104vision-verified.mkv -vf "scale=1280:720:flags=bicubic" -fps_mode cfr -r 24 -c:v libx264 -preset medium -crf 18 -an target/licensed-video-corpus/eval-bunny/bunny-104vision-720.mkv
ffmpeg -i target/licensed-video-corpus/eval-bunny/bunny-reference-720p.mkv -i target/licensed-video-corpus/eval-bunny/bunny-bicubic-baseline720.mkv -lavfi ssim -t 7.375 -f null NUL
ffmpeg -i target/licensed-video-corpus/eval-bunny/bunny-reference-720p.mkv -i target/licensed-video-corpus/eval-bunny/bunny-104vision-720.mkv -lavfi ssim -t 7.375 -f null NUL
ffmpeg -i target/licensed-video-corpus/eval-bunny/bunny-reference-720p.mkv -i target/licensed-video-corpus/eval-bunny/bunny-bicubic-baseline720.mkv -lavfi psnr -t 7.375 -f null NUL
ffmpeg -i target/licensed-video-corpus/eval-bunny/bunny-reference-720p.mkv -i target/licensed-video-corpus/eval-bunny/bunny-104vision-720.mkv -lavfi psnr -t 7.375 -f null NUL
```

Observed on Windows x64 with FFmpeg 9.0.2:

| Result (177 aligned frames) | Bicubic baseline | 104Vision CPU |
| --- | ---: | ---: |
| Compared resolution | 1,280×720 | 1,280×720 (downsampled from 1,920×1,080 output) |
| PSNR average (dB) | 38.8455 | 36.6936 |
| FFmpeg SSIM All | 0.9581 | 0.9609 |
| Processing time | — | 16.36 s total; 11.11 processed frames/s |
| CLI content class | — | Animation |

On this clip the bicubic baseline has 2.152 dB higher PSNR; 104Vision has 0.0028 higher SSIM All. These metrics disagree, the difference is small for SSIM, and the test does not establish a perceptual winner. It confirms that the measured stylized animation was routed to the animation profile and that the CPU video pipeline processed all frames. The run was offline (about 11.1 frames/s for this 640×360-to-1080p path), not real-time at 24 FPS.

This second clip expands coverage to one urban time-lapse and one stylized animation, but two clips do not validate mixed-scene adaptation, temporal consistency, subjective quality, natural degradation, or general classifier accuracy. Do not generalize these results beyond the tested sources and settings.

## Live-action reference: pedestrian area

- File: [Video Codec Test pedestrian area 1080p25.y4m.webm](https://commons.wikimedia.org/wiki/File:Video_Codec_Test_pedestrian_area_1080p25.y4m.webm)
- Creator credited on Commons: Taurus Media Technik; original source identified as the Xiph/Derf Y4M test-video collection.
- License: [CC0 1.0 Universal](https://creativecommons.org/publicdomain/zero/1.0/).
- Source properties: VP8/Vorbis, 1,920×1,080, 15.125 seconds, 25 FPS; downloaded SHA-256 `BFADAA62CCCB42DB875D50BB842AA0964FBF72040432E4097C1DF59E043E0C26`.
- Source and derivatives remain under `target/licensed-video-corpus/` and are not bundled.

The first five seconds were bicubic-downscaled to 640×360 and encoded as H.264 CRF 32. The same source segment was normalized to 25 FPS and encoded at 1080p H.264 CRF 18 as the reference. CLI CPU processing produced 125 frames at 1,920×1,080. The bicubic baseline scaled the low-resolution input directly to 1080p; both outputs were encoded as H.264 CRF 18 and scored against the same reference frames. The CLI selected `gerçek çekim`, reported zero profile transitions, processed at 10.79 frames/s, and took 11.43 seconds total. The output does not meet 25 FPS real-time throughput.

Reproduction commands (from the workspace root):

```powershell
ffmpeg -y -v error -i target/licensed-video-corpus/Video_Codec_Test_pedestrian_area_1080p25.y4m.webm -t 5 -an -vf "scale=640:360:flags=bicubic" -fps_mode cfr -r 25 -c:v libx264 -preset ultrafast -crf 32 target/licensed-video-corpus/eval-pedestrian/pedestrian-lowres.mkv
ffmpeg -y -v error -i target/licensed-video-corpus/Video_Codec_Test_pedestrian_area_1080p25.y4m.webm -t 5 -an -fps_mode cfr -r 25 -c:v libx264 -preset medium -crf 18 target/licensed-video-corpus/eval-pedestrian/pedestrian-reference-1080p.mkv
cargo +stable-x86_64-pc-windows-gnu run --release -p vision-cli --target x86_64-pc-windows-gnu -- process-video target/licensed-video-corpus/eval-pedestrian/pedestrian-lowres.mkv target/licensed-video-corpus/eval-pedestrian/pedestrian-104vision-fixed.mkv --cpu
ffmpeg -y -v error -i target/licensed-video-corpus/eval-pedestrian/pedestrian-lowres.mkv -vf "scale=1920:1080:flags=bicubic" -fps_mode cfr -r 25 -c:v libx264 -preset medium -crf 18 -an target/licensed-video-corpus/eval-pedestrian/pedestrian-bicubic-baseline.mkv
ffmpeg -i target/licensed-video-corpus/eval-pedestrian/pedestrian-reference-1080p.mkv -i target/licensed-video-corpus/eval-pedestrian/pedestrian-bicubic-baseline.mkv -lavfi ssim -t 5 -f null NUL
ffmpeg -i target/licensed-video-corpus/eval-pedestrian/pedestrian-reference-1080p.mkv -i target/licensed-video-corpus/eval-pedestrian/pedestrian-104vision-fixed.mkv -lavfi ssim -t 5 -f null NUL
ffmpeg -i target/licensed-video-corpus/eval-pedestrian/pedestrian-reference-1080p.mkv -i target/licensed-video-corpus/eval-pedestrian/pedestrian-bicubic-baseline.mkv -lavfi psnr -t 5 -f null NUL
ffmpeg -i target/licensed-video-corpus/eval-pedestrian/pedestrian-reference-1080p.mkv -i target/licensed-video-corpus/eval-pedestrian/pedestrian-104vision-fixed.mkv -lavfi psnr -t 5 -f null NUL
```

Observed on 125 aligned frames:

| Result | Bicubic baseline | 104Vision CPU |
| --- | ---: | ---: |
| Output | 1,920×1,080, 25 FPS | 1,920×1,080, 25 FPS |
| PSNR average (dB) | 33.3140 | 33.4335 |
| FFmpeg SSIM All | 0.878511 | 0.890478 |
| Processing time | — | 11.43 s; 10.79 processed frames/s |
| Initial class / transitions | — | Live action / 0 |

On this excerpt 104Vision measured 0.1195 dB higher PSNR and 0.01197 higher SSIM All than the bicubic baseline. This is one short, synthetically downscaled test segment; it does not establish general image-quality gains or temporal/perceptual quality. The source's `avg_frame_rate=1000/1` is implausible while `r_frame_rate=25/1`; the existing FFprobe fallback selected 25 FPS.

The same input was also processed on the host's NVIDIA GeForce RTX 2050 through `wgpu`/Vulkan. The GPU-selected target was 2,560×1,440, so its output was bicubic-downscaled to 1,920×1,080 and encoded at CRF 18 for an aligned comparison. It produced the same 125 frames and retained the live-action class with zero profile transitions. The first GPU run scored 5.31 frames/s. `GpuContext` then gained a one-geometry frame-resource cache for the source/output textures, bind group, uniform buffer and readback buffer.

| 1080p comparison | Bicubic baseline | 104Vision CPU | 104Vision wgpu/Vulkan |
| --- | ---: | ---: | ---: |
| PSNR average (dB) | 33.3140 | 33.4335 | 33.3442 |
| FFmpeg SSIM All | 0.878511 | 0.890478 | 0.888570 |
| Native output size | 1,920×1,080 | 1,920×1,080 | 2,560×1,440 |
| Median processing time / FPS (3 jobs) | — | 12.12 s / 10.75 | 21.39 s / 6.07 |
| Median output rate (3 jobs) | — | 22.28 MP/s | 22.39 MP/s |

Each backend ran three independent CLI jobs after the cache change. Per-run CPU processing was 10.75, 10.95 and 10.62 FPS; GPU processing was 6.09, 5.99 and 6.07 FPS. The median pixel throughput was effectively similar on these runs, despite different target resolutions. The cache raised GPU processing from the initial 5.31 FPS to a 6.07 FPS median (about 14.3%). Scoring the pre-cache GPU file against the post-cache GPU file gave infinite PSNR and SSIM All 1.0 across the aligned frames, confirming identical decoded output. These full-pipeline figures do not isolate shader, CPU NR/DR, transfer or readback costs, and do not establish a general CPU/GPU ranking.

The CLI now reports mean wall time per processed frame for NR, SR, DR, and the complete engine call. One diagnostic run on this clip measured:

| Backend / output | Engine total | NR | SR wall time | DR |
| --- | ---: | ---: | ---: | ---: |
| CPU, 1,920×1,080 | 72.18 ms | 11.83 ms | 30.21 ms | 30.14 ms |
| wgpu/Vulkan, 2,560×1,440 | 127.98 ms | 12.66 ms | 65.25 ms | 50.06 ms |

These are single-run averages from `stage_timings` in the CLI JSON report before GPU DR fusion. SR wall time includes CPU/GPU upload, dispatch, wait and readback; it is not shader execution time. The GPU run produced 2.7× as many output pixels per frame, so its stage times should not be read as a same-resolution backend comparison. At that point NR and DR remained CPU stages on the GPU path.

### GPU detail fusion follow-up

The GPU path now dispatches the same radius-2 triangle-blur, luma-detail and 3×3 bounded reconstruction used by `vision-dr` after SR, in one command submission and before the sole readback. A varied 48×40 → 96×80 integration fixture on the RTX 2050/Vulkan adapter measured maximum component error below `2e-4` against CPU DR. The CLI marks `gpu_dr_fused_into_sr_wall=true`; its `mean_sr_wall_ms` includes both GPU dispatches and readback, and `mean_dr_ms` is zero because no separate device-only timing is available.

Three release CLI jobs on the same 125-frame pedestrian input measured 9.84, 9.78 and 9.94 processing FPS (median 9.84); each produced 2,560×1,440. A single post-fusion diagnostic reported 66.76 ms mean engine time per frame (12.85 ms NR, 53.91 ms SR plus fused DR wall, 0 ms separate DR) versus the prior single-run GPU diagnostic at 127.98 ms (12.66, 65.25 and 50.06 ms). These are run-to-run wall measurements, not isolated shader timing. The prior cached GPU median was 6.07 FPS, so the new three-run median is higher on this host and clip; CPU output remains 1,920×1,080, so the figures do not show same-resolution backend superiority.

After bicubic downscaling the new GPU result to the 1080p reference size, it measured 33.3478 dB PSNR and 0.888664 SSIM All, versus 33.3442 dB / 0.888570 for the previous GPU output. Comparing the encoded 1440p outputs directly gave 50.55 dB PSNR and 0.995300 SSIM All. These checks indicate close output consistency for this one clip and encode path; they do not establish general quality.

Reproduce the GPU run and common-resolution comparison with:

```powershell
cargo +stable-x86_64-pc-windows-gnu run --release -p vision-cli --target x86_64-pc-windows-gnu -- process-video target/licensed-video-corpus/eval-pedestrian/pedestrian-lowres.mkv target/licensed-video-corpus/eval-pedestrian/pedestrian-104vision-gpu.mkv
ffmpeg -y -v error -i target/licensed-video-corpus/eval-pedestrian/pedestrian-104vision-gpu.mkv -vf "scale=1920:1080:flags=bicubic" -fps_mode cfr -r 25 -c:v libx264 -preset medium -crf 18 -an target/licensed-video-corpus/eval-pedestrian/pedestrian-104vision-gpu-1080.mkv
ffmpeg -i target/licensed-video-corpus/eval-pedestrian/pedestrian-reference-1080p.mkv -i target/licensed-video-corpus/eval-pedestrian/pedestrian-104vision-gpu-1080.mkv -lavfi ssim -t 5 -f null NUL
ffmpeg -i target/licensed-video-corpus/eval-pedestrian/pedestrian-reference-1080p.mkv -i target/licensed-video-corpus/eval-pedestrian/pedestrian-104vision-gpu-1080.mkv -lavfi psnr -t 5 -f null NUL
```
