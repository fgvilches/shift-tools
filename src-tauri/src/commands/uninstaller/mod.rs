//! App Uninstaller: lista apps instaladas, encuentra sus residuos en ~/Library
//! y mueve todo a la Papelera (recuperable). Contrato compartido por `apps`,
//! `residues` y el frontend (src/lib/types.ts -> InstalledApp / Residue / ResidueScan).

pub mod apps;
pub mod icons;
pub mod residues;

use serde::Serialize;

use crate::commands::system::CleanReport;

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct InstalledApp {
    pub name: String,
    pub bundle_id: Option<String>,
    pub version: Option<String>,
    /// Ruta absoluta del .app
    pub path: String,
    pub size_bytes: u64,
    /// "applications" | "user-applications" | "utilities"
    pub source: String,
    /// true => la UI no permite desinstalar (apps de Apple, shift-tools, /System)
    pub protected: bool,
    pub protected_reason: Option<String>,
    pub running: bool,
    /// Instalada desde la Mac App Store (tiene Contents/_MASReceipt)
    pub mas: bool,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Residue {
    pub path: String,
    /// "preferences" | "app-support" | "caches" | "logs" | "container" | "group-container"
    /// | "saved-state" | "launch-agent" | "webkit" | "http-storage" | "cookies" | "other"
    pub kind: String,
    pub size_bytes: u64,
    /// "high" (coincide el bundle id) | "medium" (solo coincide el nombre)
    pub confidence: String,
    /// Texto corto en inglés para la UI, p. ej. "bundle id match"
    pub reason: String,
    /// true si no es escribible por el usuario (p. ej. /Library/LaunchDaemons)
    pub needs_admin: bool,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ResidueScan {
    pub app: InstalledApp,
    pub residues: Vec<Residue>,
}

#[tauri::command]
pub async fn list_installed_apps() -> Result<Vec<InstalledApp>, String> {
    tauri::async_runtime::spawn_blocking(apps::list_installed_apps)
        .await
        .map_err(|e| e.to_string())?
}

/// Icono real del .app como data URL PNG; `None` si la app no tiene uno legible.
#[tauri::command]
pub async fn app_icon(app_path: String) -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        icons::app_icon_data_url(std::path::Path::new(&app_path))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn find_app_residues(app_path: String) -> Result<ResidueScan, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let app = apps::inspect_app(std::path::Path::new(&app_path))?;
        let residues = residues::find_residues(&app);
        Ok::<_, String>(ResidueScan { app, residues })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Mueve a la Papelera el .app (si `include_app`) y los residuos pedidos.
/// El backend NO confía en el frontend: recalcula los residuos y rechaza
/// cualquier ruta que no esté en ese conjunto (ver `residues::uninstall`).
#[tauri::command]
pub async fn uninstall_app(
    app_path: String,
    residue_paths: Vec<String>,
    include_app: bool,
) -> Result<Vec<CleanReport>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        residues::uninstall(std::path::Path::new(&app_path), &residue_paths, include_app)
    })
    .await
    .map_err(|e| e.to_string())?
}
