# VFR timestamp preservation

## Current behavior

`vision-media::process_video_frames` decodes frames to a raw RGBA byte stream, so the pipe itself still carries no per-frame presentation timestamps. Before decoding, FFprobe reads the video frame PTS values. A balanced `setpts` lookup graph in a temporary file assigns the matching source PTS to each raw frame before encoding. `-copyts` keeps copied audio/subtitle streams on the input timeline. The temporary graph is removed after processing or on error.

The desktop UI says source frame times are retained. Experimental frame generation remains limited to constant-rate inputs; the media layer rejects detected VFR sources when that option is selected.

## Reproducible characterization

The `preserves_vfr_timestamps_and_audio_timeline` test creates a six-frame video with a nonzero stream start and these presentation timestamps:

```text
Source: 2.0, 2.1, 2.4, 2.7, 2.8, 2.9 seconds
Output: 2.0, 2.1, 2.4, 2.7, 2.8, 2.9 seconds
Audio/video stream starts preserved; container duration: 3.023 seconds
```

The test uses installed FFmpeg/FFprobe executables and exercises the actual Rust streaming processor. It checks all six frame PTS, the nonzero audio/video stream start times, and copied audio. This is a narrow fixture, not evidence for every container or codec.

## Requirements for a real fix

- Expand timestamp verification to long CFR and VFR files, multiple containers/codecs, subtitles, and nonzero or negative stream starts.
- Measure the FFprobe prepass time and the additional timestamp memory on real long videos.
- Keep decoding, transforms, encoding, cancellation, and memory use streaming and bounded for long videos.
- Check audio/subtitle packet timing and seeking at the beginning, middle, and end of output files.

The PTS prepass is capped at 500,000 frames and 32 MiB of FFprobe JSON; filter graphs are capped at 24 MiB. This keeps memory and script size bounded, but longer files are rejected and can be split into shorter segments. The extra FFprobe frame scan adds a full timestamp-reading pass before processing; its cost on long real videos still needs measurement. The method requires FFmpeg's slash-prefixed option-value-from-file syntax for `filter_complex`; it was verified with the host's FFmpeg 9.0.2. Older or custom FFmpeg builds need explicit compatibility testing. See the [FFmpeg CLI documentation](https://ffmpeg.org/ffmpeg.html) for option values loaded from files.

The verified host's Matroska muxer reports a `1/1000` output time base. A 24 FPS MP4 fixture with microsecond PTS offsets was processed to MKV; the output PTS stayed within 0.5 ms of every source timestamp. Therefore this implementation preserves VFR cadence to Matroska's selected millisecond resolution, not every sub-millisecond source tick. A finer output clock would require a muxer/build that exposes a finer Matroska timestamp scale, or a different output container. See the [FFmpeg Matroska muxer documentation](https://ffmpeg.org/ffmpeg-formats.html).

## Transport investigation (2026-12-09)

- The installed FFmpeg 9.0.2 CLI exposes the `setts` bitstream filter, but its expressions operate on timestamps already attached to encoded packets (`N`, `PTS`, `DTS`, and packet durations). It cannot recover the source-frame PTS after the current raw RGBA pipe has discarded them. See the [FFmpeg bitstream filter documentation](https://ffmpeg.org/ffmpeg-bitstream-filters.html#setts).
- The FFmpeg rawvideo demuxer exposes a single input `framerate` option and no per-frame timestamp field, confirming the current transport limitation. See the [FFmpeg rawvideo demuxer documentation](https://ffmpeg.org/ffmpeg-formats.html#rawvideo).
- The concat demuxer can build timestamps from per-file durations, but requires a manifest of files and uses each file's duration to place the next one. Encoding each processed frame as a separate file would add substantial temporary storage and I/O, so it is not a suitable default streaming solution. See the [FFmpeg concat demuxer documentation](https://ffmpeg.org/ffmpeg-formats.html#concat).
- The host has an FFmpeg CLI build but no FFmpeg development headers/import libraries were found in the checked Windows installation locations. A native `libav*` path therefore remains unverified on this host and would require a separately licensed/buildable development/runtime distribution.

The PTS graph uses balanced range tests rather than a deeply nested linear lookup, keeping expression depth logarithmic as the frame count grows. Keep `setts` out of this path: packet-level timestamp edits after encoding cannot recover timestamps already lost by a rawvideo input.
