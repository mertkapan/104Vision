# Rust host integration

`vision-sdk` exposes the same frame processor used by the desktop app and CLI to Rust host applications. A media player, renderer, or game engine can pass decoded RGBA frames to `VisionSession::process`, then present the returned frame itself.

```rust
use vision_core::{CancelToken, Frame};
use vision_sdk::{SessionConfig, VisionSession};

let startup_samples = vec![Frame::from_rgba8(width, height, &rgba)?];
let config = SessionConfig {
    // For a same-size live pass, set this to the source height.
    output_height: height,
    ..SessionConfig::default()
};
let mut session = VisionSession::auto(&startup_samples, config).await?;
let enhanced = session.process(&frame, &CancelToken::new())?;
present_rgba(&enhanced.frame.to_rgba8(), enhanced.frame.width, enhanced.frame.height);
```

## Host responsibilities and limits

- The host owns decode, frame pacing, presentation, audio sync, and cancellation. Pass frames in display order; the SDK queues none.
- Use `SessionConfig::output_height` to choose same-size live processing or a larger output. Spatial resampling does not recreate source information.
- The optional wgpu adapter is discovered at runtime. Failure to create it selects the engine's CPU path. The returned frame report identifies the actual SR backend and measured stage times.
- Inputs and outputs use straight-alpha RGBA values in the `vision-core::Frame` representation. Host color conversion and HDR management remain the host's responsibility; HDR input is not color-managed by this SDK.
- Processing adds work to the host loop and does not promise lower latency or higher game FPS. A host must measure end-to-end cost and choose its own frame-skip/backpressure policy.
- This first SDK is Rust-only. It does not inject into another process or expose a stable C ABI. Game-renderer hooks, GPU texture interop, Vulkan/Direct3D plugin interfaces, and third-party host adapters remain planned.

Build from the workspace with `cargo build -p vision-sdk`; see `crates/vision-sdk` for the API source and CPU smoke tests.
