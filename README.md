# BatchClip

A Windows-first desktop app for cutting one local MP4 into a batch of separately named clips. No account, upload, or online service is needed to use it.

## Try it on Windows

1. Install an FFmpeg distribution with H.264 encoding (libx264). Open a new terminal and make sure `ffmpeg -version` and `ffprobe -version` work from PATH. Restart BatchClip if it was already running.
2. Download the Windows x64 setup file from this repository's Releases page **once it is available**. The preview installer is unsigned. Check the release checksum before running the installer.
3. Open an MP4, use the video playhead to mark start and end (or enter seconds), name the clip, then choose **Add clip**. Repeat as needed.
4. Choose a local folder and select **Export clips**. The original and existing outputs are never overwritten. Canceling keeps finished clips and discards the in-progress clip.

## Limits

- One source MP4 per batch, up to 100 clips. Export is sequential: H.264 MP4, with AAC audio if the source has audio. Cuts follow source frame timing.
- Preview uses the Windows WebView. If a source codec cannot be previewed, type timestamps manually; FFmpeg can still export it if it supports that codec.
- FFmpeg is not bundled. If the app cannot find it, check the desktop process's PATH.
- The queue is not saved on exit. No timeline editing, overlays, or captions in this version.

## Develop

Prerequisites: Node.js 24, stable Rust, the Windows Tauri build prerequisites, and FFmpeg/FFprobe on PATH. The app is React + TypeScript on Tauri; the export engine is a separate Rust crate.

```sh
npm ci
npm run tauri -- dev
npm run tauri -- build --bundles nsis
```

Rust tests can run without building the desktop UI. The ignored test uses FFmpeg to generate one synthetic video, then verifies two exported clips, cancellation, and refusal to overwrite.

```sh
npm run build
cargo test --locked --manifest-path clip-core/Cargo.toml -- --include-ignored
```

The Windows build workflow checks Rust with real synthetic media on Linux and builds a Windows x64 installer. It does not claim a manual Windows install or live UI test.
