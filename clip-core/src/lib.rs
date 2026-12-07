use serde::Deserialize;
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};
use tempfile::Builder;

#[derive(Clone, Debug, Deserialize)]
pub struct Clip {
    pub name: String,
    pub start: f64,
    pub end: f64,
}
#[derive(Debug)]
pub struct ExportPlan {
    pub source: PathBuf,
    pub output: PathBuf,
    pub clips: Vec<Clip>,
}
#[derive(Debug, PartialEq, Eq)]
pub enum ExportError {
    Cancelled,
    Error(String),
}
impl From<std::io::Error> for ExportError {
    fn from(value: std::io::Error) -> Self {
        Self::Error(value.to_string())
    }
}

fn command(program: &str) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    cmd
}

fn safe_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    !name.is_empty()
        && name.len() <= 70
        && name.trim() == name
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b' ' | b'-' | b'_'))
        && !matches!(lower.as_str(), "con" | "prn" | "aux" | "nul")
        && !(lower.len() == 4
            && (lower.starts_with("com") || lower.starts_with("lpt"))
            && lower.as_bytes()[3].is_ascii_digit())
}

pub fn validate_clips(clips: &[Clip], duration: f64) -> Result<(), String> {
    if !duration.is_finite() || duration <= 0.0 {
        return Err("The source video has no usable duration.".into());
    }
    if clips.is_empty() || clips.len() > 100 {
        return Err("Add between 1 and 100 clips.".into());
    }
    let mut names = HashSet::new();
    for clip in clips {
        if !safe_name(&clip.name) {
            return Err("Use a unique clip name (1–70 characters: letters, numbers, spaces, '-' or '_'). Reserved Windows names aren’t allowed.".into());
        }
        if !names.insert(clip.name.to_ascii_lowercase()) {
            return Err(format!("Duplicate output name: {}.", clip.name));
        }
        if !clip.start.is_finite()
            || !clip.end.is_finite()
            || clip.start < 0.0
            || clip.end - clip.start < 0.01
            || clip.end > duration + 0.000_001
        {
            return Err(format!(
                "{}: choose a range of at least 0.01 seconds within the video.",
                clip.name
            ));
        }
    }
    Ok(())
}

pub fn probe_mp4(path: &Path) -> Result<f64, String> {
    if !path.is_absolute()
        || !path.is_file()
        || !path
            .extension()
            .and_then(|x| x.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case("mp4"))
    {
        return Err("Choose a local MP4 file.".into());
    }
    let result = command("ffprobe")
        .args([
            "-v",
            "error",
            "-protocol_whitelist",
            "file,pipe",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=codec_type:format=duration",
            "-of",
            "default=noprint_wrappers=1",
        ])
        .arg(path)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| {
            format!("Could not start ffprobe. Install FFmpeg and add it to PATH. ({e})")
        })?;
    if !result.status.success() {
        return Err(
            "FFprobe could not read this MP4. Try opening it in a video player first.".into(),
        );
    }
    let text = String::from_utf8_lossy(&result.stdout);
    if !text.lines().any(|line| line.trim() == "codec_type=video") {
        return Err("The MP4 does not contain a video stream.".into());
    }
    text.lines()
        .find_map(|line| line.trim().strip_prefix("duration=")?.parse::<f64>().ok())
        .filter(|d| d.is_finite() && *d > 0.0)
        .ok_or_else(|| "The MP4 has no usable duration.".into())
}

pub fn export_batch(
    plan: &ExportPlan,
    cancel: &AtomicBool,
    mut progress: impl FnMut(usize, bool),
) -> Result<Vec<PathBuf>, ExportError> {
    let duration = probe_mp4(&plan.source).map_err(ExportError::Error)?;
    validate_clips(&plan.clips, duration).map_err(ExportError::Error)?;
    if !plan.output.is_absolute() || !plan.output.is_dir() {
        return Err(ExportError::Error(
            "Choose an existing local export folder.".into(),
        ));
    }
    let outputs: Vec<_> = plan
        .clips
        .iter()
        .map(|v| plan.output.join(format!("{}.mp4", v.name)))
        .collect();
    for path in &outputs {
        match fs::symlink_metadata(path) {
            Ok(_) => {
                return Err(ExportError::Error(format!(
                    "{} already exists. Rename the clip or choose another folder.",
                    path.display()
                )));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    let mut written = Vec::new();
    for (index, (clip, output)) in plan.clips.iter().zip(outputs).enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err(ExportError::Cancelled);
        }
        progress(index, false);
        export_one(&plan.source, clip, &output, cancel)?;
        written.push(output);
        progress(index, true);
    }
    Ok(written)
}

fn tail_log(mut file: File) -> String {
    let bytes = file.metadata().map(|x| x.len()).unwrap_or(0);
    let _ = file.seek(SeekFrom::Start(bytes.saturating_sub(4096)));
    let mut text = Vec::new();
    let _ = file.take(4096).read_to_end(&mut text);
    String::from_utf8_lossy(&text).trim().to_owned()
}

fn export_one(
    source: &Path,
    clip: &Clip,
    output: &Path,
    cancel: &AtomicBool,
) -> Result<(), ExportError> {
    let parent = output.parent().expect("validated destination has a parent");
    let temporary = Builder::new()
        .prefix(".batchclip-")
        .suffix(".mp4")
        .tempfile_in(parent)?
        .into_temp_path();
    let log = tempfile::tempfile()?;
    let mut child = command("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostdin",
            "-y",
            "-protocol_whitelist",
            "file,pipe",
            "-ss",
        ])
        .arg(format!("{:.6}", clip.start))
        .arg("-i")
        .arg(source)
        .arg("-t")
        .arg(format!("{:.6}", clip.end - clip.start))
        .args([
            "-map",
            "0:v:0",
            "-map",
            "0:a:0?",
            "-map_metadata",
            "-1",
            "-c:v",
            "libx264",
            "-preset",
            "fast",
            "-crf",
            "20",
            "-pix_fmt",
            "yuv420p",
            "-vf",
            "pad=ceil(iw/2)*2:ceil(ih/2)*2",
            "-c:a",
            "aac",
            "-movflags",
            "+faststart",
            "-f",
            "mp4",
        ])
        .arg(&temporary)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log.try_clone()?)
        .spawn()
        .map_err(|error| {
            ExportError::Error(format!(
                "Could not start FFmpeg. Ensure it is installed and on PATH. ({error})"
            ))
        })?;
    let status = loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(ExportError::Cancelled);
        }
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => thread::sleep(Duration::from_millis(60)),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error.into());
            }
        }
    };
    if !status.success() {
        return Err(ExportError::Error(format!(
            "Could not export {}: {}",
            clip.name,
            tail_log(log)
        )));
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(ExportError::Cancelled);
    }
    // Publish the finished clip only; never replace an existing destination.
    temporary.persist_noclobber(output).map_err(|e| {
        ExportError::Error(format!(
            "Could not save {} without overwriting a file: {}",
            clip.name, e.error
        ))
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(name: &str, start: f64, end: f64) -> Clip {
        Clip {
            name: name.into(),
            start,
            end,
        }
    }

    #[test]
    fn validates_names_ranges_and_conflicts() {
        assert!(validate_clips(&[clip("01 - Intro", 0.0, 2.0)], 3.0).is_ok());
        assert!(validate_clips(&[clip("same", 0.0, 1.0), clip("SAME", 1.0, 2.0)], 3.0).is_err());
        for name in ["../elsewhere", "COM1", "trailing ", "null:"] {
            assert!(validate_clips(&[clip(name, 0.0, 1.0)], 2.0).is_err());
        }
        for (start, end) in [(2.0, 1.0), (0.0, 4.0), (f64::NAN, 1.0), (0.0, 0.0001)] {
            assert!(validate_clips(&[clip("range", start, end)], 3.0).is_err());
        }
    }

    #[test]
    #[ignore = "requires ffmpeg with libx264 and ffprobe on PATH"]
    fn exports_two_real_mp4_clips_and_does_not_overwrite() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("sample.mp4");
        let input = command("ffmpeg")
            .args([
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=160x90:rate=30",
                "-t",
                "3",
                "-pix_fmt",
                "yuv420p",
                "-c:v",
                "libx264",
                "-threads",
                "1",
            ])
            .arg(&source)
            .status()
            .unwrap();
        assert!(input.success());
        let plan = ExportPlan {
            source,
            output: temp.path().to_owned(),
            clips: vec![clip("intro", 0.0, 0.5), clip("later", 1.0, 2.0)],
        };
        let cancel = AtomicBool::new(true);
        assert_eq!(
            export_batch(&plan, &cancel, |_, _| {}),
            Err(ExportError::Cancelled)
        );
        assert!(!temp.path().join("intro.mp4").exists());
        cancel.store(false, Ordering::Relaxed);
        let mut signals = Vec::new();
        let files = export_batch(&plan, &cancel, |i, done| signals.push((i, done))).unwrap();
        assert_eq!(signals, [(0, false), (0, true), (1, false), (1, true)]);
        assert!((probe_mp4(&files[0]).unwrap() - 0.5).abs() < 0.08);
        assert!((probe_mp4(&files[1]).unwrap() - 1.0).abs() < 0.08);
        let before = fs::read(&files[0]).unwrap();
        assert!(export_batch(&plan, &cancel, |_, _| {}).is_err());
        assert_eq!(fs::read(&files[0]).unwrap(), before);
        assert!(fs::read_dir(temp.path()).unwrap().all(|e| {
            !e.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".batchclip-")
        }));
    }
}
