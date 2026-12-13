//! Letter templates. They live in the settings, so they travel with the data
//! folder; the compose window inserts them, the settings edit them.

use tauri::{AppHandle, Emitter, State};

use crate::models::{Settings, Template};
use crate::AppState;

type CmdResult<T> = Result<T, String>;

fn store(app: &AppHandle, state: &AppState, s: Settings) -> CmdResult<Settings> {
    state
        .store
        .set_settings(s.clone())
        .map_err(|e| format!("{e:#}"))?;
    let _ = app.emit("settings-changed", s.clone());
    Ok(s)
}

/// Add a template, or replace the one with the same id.
#[tauri::command]
pub fn template_save(
    app: AppHandle,
    state: State<'_, AppState>,
    mut template: Template,
) -> CmdResult<Settings> {
    template.name = template.name.trim().to_string();
    if template.name.is_empty() {
        return Err("empty name".into());
    }
    if template.id.is_empty() {
        template.id = uuid::Uuid::new_v4().to_string();
    }
    let mut s = state.store.settings();
    match s.templates.iter_mut().find(|t| t.id == template.id) {
        Some(t) => *t = template,
        None => s.templates.push(template),
    }
    store(&app, &state, s)
}

#[tauri::command]
pub fn template_delete(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> CmdResult<Settings> {
    let mut s = state.store.settings();
    s.templates.retain(|t| t.id != id);
    store(&app, &state, s)
}

/// Bring the main window up with the settings open at `section` (from a
/// compose window, say).
#[tauri::command]
pub fn open_settings(app: AppHandle, section: String) {
    crate::tray::show_main(&app);
    let _ = app.emit_to("main", "open-settings", section);
}
