//! Iconos reales de cada app: lee CFBundleIconFile de Info.plist, convierte el
//! .icns con `sips` a un PNG pequeño (en caché temporal) y devuelve un data URL.
//! Si la app no tiene icono legible, devuelve `None` y la UI usa un placeholder.

use base64::Engine;
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::UNIX_EPOCH;

use crate::util;

/// Lado máximo del PNG generado (píxeles). Se muestra a ~24 px en la tabla.
const ICON_PX: &str = "96";

/// Nombre del archivo de icono declarado en el plist (ya convertido a JSON).
pub fn icon_file_name(json: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let name = value.get("CFBundleIconFile")?.as_str()?.trim();
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

/// Respaldo cuando el icono declarado no existe (algunas apps renombran
/// AppIcon → AmphIcon_v1…): el .icns más grande de Resources.
fn largest_icns(resources: &Path) -> Option<PathBuf> {
    fs::read_dir(resources)
        .ok()?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("icns")) && p.is_file())
        .max_by_key(|p| fs::metadata(p).map(|m| m.len()).unwrap_or(0))
}

fn cache_dir() -> PathBuf {
    std::env::temp_dir().join("shift-tools-app-icons")
}

/// Data URL `image/png` del icono del bundle, o `None` si no hay icono utilizable.
pub fn app_icon_data_url(app: &Path) -> Result<Option<String>, String> {
    let plist = app.join("Contents").join("Info.plist");
    if !plist.is_file() {
        return Ok(None);
    }
    let json = util::run(
        "plutil",
        &["-convert", "json", "-o", "-", plist.to_string_lossy().as_ref()],
    )?;
    let Some(mut file) = icon_file_name(&json) else {
        return Ok(None);
    };
    if Path::new(&file).extension().is_none() {
        file.push_str(".icns");
    }
    let resources = app.join("Contents").join("Resources");
    let declared = resources.join(&file);
    let Some(icns) = (if declared.is_file() {
        Some(declared)
    } else {
        largest_icns(&resources)
    }) else {
        return Ok(None);
    };

    // Clave de caché: ruta del bundle + tamaño y fecha del .icns (cambia al actualizar la app).
    let meta = fs::metadata(&icns).map_err(|e| e.to_string())?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut hasher = DefaultHasher::new();
    app.hash(&mut hasher);
    mtime.hash(&mut hasher);
    meta.len().hash(&mut hasher);

    let dir = cache_dir();
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let out = dir.join(format!("{:016x}.png", hasher.finish()));
    if !out.is_file() {
        let result = Command::new("sips")
            .args(["-s", "format", "png", "-Z", ICON_PX])
            .arg(&icns)
            .arg("--out")
            .arg(&out)
            .output()
            .map_err(|e| format!("failed to run sips: {e}"))?;
        if !result.status.success() || !out.is_file() {
            return Ok(None);
        }
    }
    let bytes = fs::read(&out).map_err(|e| e.to_string())?;
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    Ok(Some(format!("data:image/png;base64,{encoded}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_file_name_reads_declared_icon() {
        let json = r#"{"CFBundleIdentifier":"com.x","CFBundleIconFile":"AppIcon"}"#;
        assert_eq!(icon_file_name(json).as_deref(), Some("AppIcon"));
    }

    #[test]
    fn icon_file_name_missing_or_blank_is_none() {
        assert_eq!(icon_file_name(r#"{"CFBundleName":"A"}"#), None);
        assert_eq!(icon_file_name(r#"{"CFBundleIconFile":"  "}"#), None);
        assert_eq!(icon_file_name("not json"), None);
    }

    #[test]
    fn real_app_with_declared_missing_icon_falls_back_to_icns() {
        // Amphetamine declara "AppIcon" pero sus .icns se llaman AmphIcon_v*.
        let app = Path::new("/Applications/Amphetamine.app");
        if !app.is_dir() {
            return; // depende de la máquina; sin la app no hay nada que probar
        }
        let url = app_icon_data_url(app).expect("icono legible");
        let url = url.expect("debe encontrar un icns de respaldo");
        assert!(url.starts_with("data:image/png;base64,"));
    }

    #[test]
    fn app_without_plist_has_no_icon() {
        let missing = std::env::temp_dir().join("shift-tools-icon-missing-XYZ.app");
        assert_eq!(app_icon_data_url(&missing), Ok(None));
    }
}
