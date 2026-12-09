# Security and privacy

- Local files are processed locally. The application does not upload media or collect telemetry.
- Media paths and contents are untrusted. Check file type, dimensions, pixel count, and memory use before processing.
- Invoke FFmpeg/FFprobe with argument APIs, bounded time/resources, and no shell interpolation.
- Preserve original media; write exports to a user-selected destination.
- Treat remote URLs as unsupported unless a documented, permitted integration is implemented. Do not bypass DRM or access controls.
- Restrict Tauri capabilities to the commands and dialogs needed by this app.
- Do not load or execute ANR or model binaries until their source, integrity, compatibility, and license are verified.
- Avoid recording personal paths and media metadata in diagnostic logs.
