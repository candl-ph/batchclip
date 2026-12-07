#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use batchclip_core::{Clip, ExportError, ExportPlan, export_batch, probe_mp4};
use serde::Serialize;
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;

#[derive(Default)]
struct Selection {
    source: Option<PathBuf>,
    output: Option<PathBuf>,
    active: Option<Arc<AtomicBool>>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct SourceInfo {
    path: String,
    name: String,
    duration: f64,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ExportProgress {
    current: usize,
    completed: usize,
    total: usize,
    name: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ExportResult {
    completed: Vec<String>,
    cancelled: bool,
    error: Option<String>,
}

type SelectionState = Mutex<Selection>;

#[tauri::command]
async fn choose_source(
    app: AppHandle,
    selection: State<'_, SelectionState>,
) -> Result<Option<SourceInfo>, String> {
    let dialog_app = app.clone();
    let path = tauri::async_runtime::spawn_blocking(move || {
        dialog_app
            .dialog()
            .file()
            .add_filter("MP4 video", &["mp4"])
            .blocking_pick_file()
    })
    .await
    .map_err(|e| e.to_string())?;
    let Some(path) = path else {
        return Ok(None);
    };
    let path = path.into_path().map_err(|e| e.to_string())?;
    let probe_path = path.clone();
    let duration = tauri::async_runtime::spawn_blocking(move || probe_mp4(&probe_path))
        .await
        .map_err(|e| e.to_string())??;
    let path_text = path
        .to_str()
        .ok_or("This filename cannot be shown in the preview.")?
        .to_owned();
    let name = path
        .file_name()
        .ok_or("Missing filename.")?
        .to_string_lossy()
        .into_owned();
    let mut state = selection.lock().map_err(|_| "App state unavailable.")?;
    if state.active.is_some() {
        return Err("Wait for the current export to finish.".into());
    }
    // Scope only the exact local file picked in the native dialog.
    app.asset_protocol_scope()
        .allow_file(&path)
        .map_err(|e| e.to_string())?;
    state.source = Some(path);
    Ok(Some(SourceInfo {
        path: path_text,
        name,
        duration,
    }))
}

#[tauri::command]
async fn choose_output(
    app: AppHandle,
    selection: State<'_, SelectionState>,
) -> Result<Option<String>, String> {
    let chosen =
        tauri::async_runtime::spawn_blocking(move || app.dialog().file().blocking_pick_folder())
            .await
            .map_err(|e| e.to_string())?;
    let Some(chosen) = chosen else {
        return Ok(None);
    };
    let path = chosen.into_path().map_err(|e| e.to_string())?;
    let label = path.to_string_lossy().into_owned();
    let mut state = selection.lock().map_err(|_| "App state unavailable.")?;
    if state.active.is_some() {
        return Err("Wait for the current export to finish.".into());
    }
    state.output = Some(path);
    Ok(Some(label))
}

#[tauri::command]
async fn start_export(
    app: AppHandle,
    selection: State<'_, SelectionState>,
    clips: Vec<Clip>,
) -> Result<ExportResult, String> {
    let cancel = Arc::new(AtomicBool::new(false));
    let plan = {
        let mut locked = selection.lock().map_err(|_| "App state unavailable.")?;
        if locked.active.is_some() {
            return Err("An export is already running.".into());
        }
        let source = locked.source.clone().ok_or("Choose a source MP4 first.")?;
        let output = locked
            .output
            .clone()
            .ok_or("Choose an export folder first.")?;
        locked.active = Some(cancel.clone());
        ExportPlan {
            source,
            output,
            clips,
        }
    };
    let result = tauri::async_runtime::spawn_blocking(move || {
        let mut completed = Vec::new();
        let result = export_batch(&plan, &cancel, |index, finished| {
            let name = plan.clips[index].name.clone();
            if finished {
                completed.push(format!("{name}.mp4"));
            }
            let _ = app.emit(
                "batchclip-progress",
                ExportProgress {
                    current: index + 1,
                    completed: completed.len(),
                    total: plan.clips.len(),
                    name,
                },
            );
        });
        match result {
            Ok(_) => ExportResult {
                completed,
                cancelled: false,
                error: None,
            },
            Err(ExportError::Cancelled) => ExportResult {
                completed,
                cancelled: true,
                error: None,
            },
            Err(ExportError::Error(error)) => ExportResult {
                completed,
                cancelled: false,
                error: Some(error),
            },
        }
    })
    .await;
    selection
        .lock()
        .map_err(|_| "App state unavailable.")?
        .active = None;
    result.map_err(|e| e.to_string())
}

#[tauri::command]
fn cancel_export(selection: State<'_, SelectionState>) -> Result<(), String> {
    let locked = selection.lock().map_err(|_| "App state unavailable.")?;
    if let Some(cancel) = &locked.active {
        cancel.store(true, Ordering::Relaxed);
    }
    Ok(())
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(SelectionState::default())
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                let selection = window.state::<SelectionState>();
                if let Ok(locked) = selection.lock() {
                    if let Some(cancel) = &locked.active {
                        api.prevent_close();
                        cancel.store(true, Ordering::Relaxed);
                        let _ = window.emit("batchclip-close-blocked", ());
                    }
                };
            }
        })
        .invoke_handler(tauri::generate_handler![
            choose_source,
            choose_output,
            start_export,
            cancel_export
        ])
        .run(tauri::generate_context!())
        .expect("could not start BatchClip");
}
