# 104Vision development rules

- Keep user media local. Never upload it or replace/delete the source file.
- Do not claim AI, GPU acceleration, FPS, memory capacity, or image-quality gains unless the code path or measurement proves it.
- Call bicubic, Lanczos, edge-adaptive, and any future model by their real method names. Do not call interpolation AI super resolution.
- Preserve color and alpha where supported. Surface unsupported HDR, codec, and metadata behavior clearly.
- Use safe process argument APIs; never compose user input into a shell command.
- Keep GPU discovery optional and provide a real CPU fallback.
- Keep UI and image/video processing responsive, cancellable, and bounded in memory.
- Add features in working slices; empty modules and inert controls are not acceptable.
- Before shipping a third-party model, runtime, binary, or shader, check both code and model licenses and retain required notices.
- Run the narrowest relevant verification after meaningful changes and report failures as failures.
- Record implemented, experimental, planned, and blocked work separately in `ROADMAP.md`.
