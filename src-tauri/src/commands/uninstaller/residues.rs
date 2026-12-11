//! Búsqueda de residuos de apps macOS en ~/Library (y /Library) y
//! desinstalación SEGURA: todo se mueve a la Papelera con `fs::rename`;
//! jamás se copia ni se borra in situ, jamás se sigue un symlink.
//! El backend no confía en el frontend: `uninstall` recalcula los
//! residuos y solo acepta rutas EXACTAS de ese conjunto.

use super::{InstalledApp, Residue};
use crate::commands::system::CleanReport;
use crate::util;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Nombres demasiado genéricos: nunca se usa la coincidencia por nombre
/// de app contra ellos (una app llamada "Notes" no reclama ~/Library/Notes).
const GENERIC_NAMES: &[&str] = &[
    "notes",
    "mail",
    "safari",
    "music",
    "photos",
    "preview",
    "calendar",
    "contacts",
    "finder",
    "dock",
    "system",
    "library",
    "cache",
    "caches",
    "logs",
    "data",
    "support",
    "shared",
    "default",
    "preferences",
    "temp",
    "tmp",
    "user",
    "users",
    "helper",
];

/// Directorios raíz de búsqueda: jamás son objetivo de borrado (guarda de
/// `is_safe_target`), tanto bajo ~/Library como bajo /Library.
const ROOT_DIR_NAMES: &[&str] = &[
    "Preferences",
    "Preferences/ByHost",
    "Application Support",
    "Caches",
    "Logs",
    "Containers",
    "Group Containers",
    "WebKit",
    "HTTPStorages",
    "Application Scripts",
    "Cookies",
    "Saved Application State",
    "LaunchAgents",
    "LaunchDaemons",
    "PrivilegedHelperTools",
];

/// Cómo se compara el nombre de cada entrada contra el bundle id.
#[derive(Clone, Copy, PartialEq)]
enum MatchStyle {
    /// Carpeta llamada exactamente `<id>` (o prefijo `<id>.`).
    Dir,
    /// Group Containers: `<id>`, `TEAMID.<id>` o `group.<id>`.
    Group,
    /// Archivo `<id>.plist` (Preferences, LaunchAgents, LaunchDaemons).
    Plist,
    /// ByHost: `<id>.<UUID>.plist` (el "exacto" ya lleva sufijo).
    ByHost,
    /// Cookies: `<id>.binarycookies`.
    Cookies,
    /// Saved Application State: `<id>.savedState`.
    SavedState,
}

/// Un directorio que se escanea con `read_dir` plano (sin globbing ni recursión).
struct RootSpec {
    /// Nombre de la carpeta bajo la "Library" correspondiente.
    dir: &'static str,
    /// kind del Residue (preferences, caches, ...).
    kind: &'static str,
    style: MatchStyle,
    /// Si aquí vale también la coincidencia por nombre de app.
    name_match: bool,
}

static USER_ROOTS: &[RootSpec] = &[
    RootSpec { dir: "Preferences", kind: "preferences", style: MatchStyle::Plist, name_match: true },
    RootSpec { dir: "Preferences/ByHost", kind: "preferences", style: MatchStyle::ByHost, name_match: false },
    RootSpec { dir: "Application Support", kind: "app-support", style: MatchStyle::Dir, name_match: true },
    RootSpec { dir: "Caches", kind: "caches", style: MatchStyle::Dir, name_match: true },
    RootSpec { dir: "Logs", kind: "logs", style: MatchStyle::Dir, name_match: true },
    RootSpec { dir: "Containers", kind: "container", style: MatchStyle::Dir, name_match: false },
    RootSpec { dir: "WebKit", kind: "webkit", style: MatchStyle::Dir, name_match: false },
    RootSpec { dir: "HTTPStorages", kind: "http-storage", style: MatchStyle::Dir, name_match: false },
    RootSpec { dir: "Application Scripts", kind: "other", style: MatchStyle::Dir, name_match: false },
    RootSpec { dir: "Cookies", kind: "cookies", style: MatchStyle::Cookies, name_match: false },
    RootSpec { dir: "Saved Application State", kind: "saved-state", style: MatchStyle::SavedState, name_match: false },
    RootSpec { dir: "Group Containers", kind: "group-container", style: MatchStyle::Group, name_match: false },
    RootSpec { dir: "LaunchAgents", kind: "launch-agent", style: MatchStyle::Plist, name_match: false },
];

static SYSTEM_ROOTS: &[RootSpec] = &[
    RootSpec { dir: "Application Support", kind: "app-support", style: MatchStyle::Dir, name_match: true },
    RootSpec { dir: "Caches", kind: "caches", style: MatchStyle::Dir, name_match: true },
    RootSpec { dir: "Preferences", kind: "preferences", style: MatchStyle::Plist, name_match: true },
    RootSpec { dir: "LaunchAgents", kind: "launch-agent", style: MatchStyle::Plist, name_match: false },
    RootSpec { dir: "LaunchDaemons", kind: "launch-agent", style: MatchStyle::Plist, name_match: false },
    RootSpec { dir: "PrivilegedHelperTools", kind: "other", style: MatchStyle::Dir, name_match: false },
];

/// Busca los residuos de una app en ~/Library y /Library.
pub fn find_residues(app: &InstalledApp) -> Vec<Residue> {
    find_residues_in(
        &util::home().join("Library"),
        Path::new("/Library"),
        app.bundle_id.as_deref(),
        &app.name,
    )
}

/// Escanea `user_lib` (~/Library) y `system_lib` (/Library) buscando residuos
/// del bundle id / nombre indicados. SIN globbing ni recursión: `read_dir`
/// plano por directorio raíz, comparando nombres de entrada. Nunca se
/// coincide por subcadena (`com.foo.app2` NO matchea `com.foo.app`).
pub fn find_residues_in(
    user_lib: &Path,
    system_lib: &Path,
    bundle_id: Option<&str>,
    app_name: &str,
) -> Vec<Residue> {
    // Apps de Apple: ni residuos ni papelera.
    if let Some(id) = bundle_id {
        if id.starts_with("com.apple.") {
            return Vec::new();
        }
    }
    let bundle_id = bundle_id.filter(|id| !id.is_empty());

    // La coincidencia por nombre solo se usa con nombres informativos.
    let name_matchable =
        app_name.chars().count() >= 4 && !GENERIC_NAMES.contains(&app_name.to_lowercase().as_str());

    let mut found: HashMap<String, Residue> = HashMap::new();
    for spec in USER_ROOTS {
        scan_root(user_lib, spec, bundle_id, app_name, name_matchable, user_lib, &mut found);
    }
    for spec in SYSTEM_ROOTS {
        scan_root(system_lib, spec, bundle_id, app_name, name_matchable, user_lib, &mut found);
    }

    // Dedupe por ruta (gana "high") y orden: high primero, tamaño desc.
    let mut residues: Vec<Residue> = found.into_values().collect();
    residues.sort_by(|a, b| {
        let high_first = (b.confidence == "high").cmp(&(a.confidence == "high"));
        high_first.then(b.size_bytes.cmp(&a.size_bytes))
    });
    residues
}

/// Escanea un único directorio raíz comparando nombres de entrada.
fn scan_root(
    base: &Path,
    spec: &RootSpec,
    bundle_id: Option<&str>,
    app_name: &str,
    name_matchable: bool,
    user_lib: &Path,
    found: &mut HashMap<String, Residue>,
) {
    let root = base.join(spec.dir);
    let Ok(entries) = std::fs::read_dir(&root) else {
        return; // la carpeta no existe en esta máquina: nada que buscar
    };
    for entry in entries.flatten() {
        // Nombres no-UTF8 no pueden coincidir con ningún id: se omiten.
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let Some((confidence, reason)) =
            match_reason(&name, spec, bundle_id, name_matchable, app_name)
        else {
            continue;
        };
        let path = root.join(&name);
        let residue = Residue {
            path: path.to_string_lossy().into_owned(),
            kind: spec.kind.to_string(),
            size_bytes: entry_size(&path),
            confidence: confidence.to_string(),
            reason: reason.to_string(),
            // Fuera de ~/Library (p. ej. /Library) hace falta admin.
            needs_admin: !path.starts_with(user_lib),
        };
        // Dedupe por ruta: si coincide por id y por nombre, queda high.
        let high = residue.confidence == "high";
        let replace = match found.get(&residue.path) {
            None => true,
            Some(existing) => high && existing.confidence != "high",
        };
        if replace {
            found.insert(residue.path.clone(), residue);
        }
    }
}

/// Clasifica un nombre de entrada contra el bundle id / nombre de app.
/// Devuelve (confidence, reason) o None si no hay coincidencia.
fn match_reason(
    name: &str,
    spec: &RootSpec,
    bundle_id: Option<&str>,
    name_matchable: bool,
    app_name: &str,
) -> Option<(&'static str, &'static str)> {
    const HIGH: (&str, &str) = ("high", "bundle id match");
    const PREFIX: (&str, &str) = ("medium", "related bundle id (shared prefix)");
    const NAME: (&str, &str) = ("medium", "name match");

    if let Some(id) = bundle_id {
        let dotted = format!("{id}.");
        match spec.style {
            MatchStyle::Dir => {
                if name == id {
                    return Some(HIGH);
                }
                // Prefijo `<id>.`: helper del mismo desarrollador (puede ser
                // otra app: com.google.Chrome vs com.google.Chrome.canary).
                if name.starts_with(&dotted) {
                    return Some(PREFIX);
                }
            }
            MatchStyle::Group => {
                // Formatos reales: <id>, TEAMID.<id> y group.<id>.
                if name == id || name == format!("group.{id}") || name.ends_with(&format!(".{id}")) {
                    return Some(HIGH);
                }
                if name.starts_with(&dotted) {
                    return Some(PREFIX);
                }
            }
            MatchStyle::Plist => {
                if name == format!("{id}.plist") {
                    return Some(HIGH);
                }
                if name.starts_with(&dotted) && name.ends_with(".plist") {
                    return Some(PREFIX);
                }
            }
            MatchStyle::ByHost => {
                // ByHost ya es "<id>.<UUID>.plist": se exige el prefijo del id.
                if name.starts_with(&dotted) && name.ends_with(".plist") {
                    return Some(HIGH);
                }
            }
            MatchStyle::Cookies => {
                if name == format!("{id}.binarycookies") {
                    return Some(HIGH);
                }
                if name.starts_with(&dotted) && name.ends_with(".binarycookies") {
                    return Some(PREFIX);
                }
            }
            MatchStyle::SavedState => {
                if name == format!("{id}.savedState") {
                    return Some(HIGH);
                }
                if name.starts_with(&dotted) && name.ends_with(".savedState") {
                    return Some(PREFIX);
                }
            }
        }
    }

    // Coincidencia por nombre: SOLO nombre exacto (case-insensitive), y solo
    // carpetas en Application Support / Caches / Logs y Preferences/<Name>.plist.
    if name_matchable && spec.name_match {
        let lower = name.to_lowercase();
        if spec.style == MatchStyle::Dir && lower == app_name.to_lowercase() {
            return Some(NAME);
        }
        if spec.style == MatchStyle::Plist && lower == format!("{}.plist", app_name.to_lowercase()) {
            return Some(NAME);
        }
    }
    None
}

/// Tamaño en disco sin seguir symlinks (un symlink pesa 0).
fn entry_size(path: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.file_type().is_symlink() {
        return 0;
    }
    if meta.is_dir() {
        util::dir_size(path)
    } else {
        meta.len()
    }
}

/// Desinstala una app: mueve a la Papelera el .app (si `include_app`) y los
/// residuos pedidos. El backend NO confía en el frontend: recalcula los
/// residuos de la app y rechaza, entrada por entrada (sin abortar el resto),
/// cualquier ruta que no esté en ese conjunto.
pub fn uninstall(
    app_path: &Path,
    residue_paths: &[String],
    include_app: bool,
) -> Result<Vec<CleanReport>, String> {
    // 1. Validación del .app: canónico, bundle .app real, bajo /Applications.
    let canonical = std::fs::canonicalize(app_path)
        .map_err(|e| format!("cannot access {}: {e}", app_path.display()))?;
    let file_name = canonical
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_string();
    if !file_name.ends_with(".app") || !canonical.is_dir() {
        return Err(format!("{} is not an app bundle", canonical.display()));
    }
    let home = util::home();
    let in_applications =
        canonical.starts_with("/Applications") || canonical.starts_with(home.join("Applications"));
    if !in_applications {
        return Err(format!(
            "{} is not under /Applications or ~/Applications",
            canonical.display()
        ));
    }

    let app = super::apps::inspect_app(&canonical)?;
    if app.protected {
        return Err(app
            .protected_reason
            .unwrap_or_else(|| format!("{} is protected and cannot be uninstalled", app.name)));
    }
    // Nunca nos desinstalamos a nosotros mismos.
    if app.bundle_id.as_deref() == Some(super::apps::OWN_BUNDLE_ID) {
        return Err("shift-tools cannot uninstall itself".to_string());
    }
    if super::apps::is_running(&canonical) {
        return Err(format!("{} is running. Quit it first.", app.name));
    }

    let trash = util::home().join(".Trash");
    let user_lib = util::home().join("Library");
    let mut reports: Vec<CleanReport> = Vec::new();

    // 6. El .app va primero (si se pidió). Su seguridad ya quedó validada
    // arriba: canónico, .app real bajo /Applications, no protegido, no activo.
    if include_app {
        reports.push(trash_report(&canonical, &trash, file_name));
    }

    // 2. Solo se aceptan rutas EXACTAS (string) del conjunto recalculado.
    let allowed = find_residues(&app);
    for requested in residue_paths {
        let Some(res) = allowed.iter().find(|r| r.path == *requested) else {
            reports.push(CleanReport {
                id: requested.clone(),
                label: label_of(requested),
                freed_bytes: 0,
                ok: false,
                error: Some("not a recognized residue of this app".to_string()),
            });
            continue;
        };
        // 3. Residuos de /Library: v1 no escala privilegios.
        if res.needs_admin {
            reports.push(CleanReport {
                id: res.path.clone(),
                label: label_of(&res.path),
                freed_bytes: 0,
                ok: false,
                error: Some("requires administrator privileges — remove it manually".to_string()),
            });
            continue;
        }
        // 4. Guarda de seguridad: SIEMPRE antes de mover.
        let path = Path::new(&res.path);
        if let Err(err) = is_safe_target(path, &user_lib) {
            reports.push(CleanReport {
                id: res.path.clone(),
                label: label_of(&res.path),
                freed_bytes: 0,
                ok: false,
                error: Some(err),
            });
            continue;
        }
        // 5. Mover a la Papelera.
        reports.push(trash_report(path, &trash, label_of(&res.path)));
    }

    Ok(reports)
}

/// Mueve `path` a `trash_dir` con `fs::rename` (sin copias, sin borrados,
/// recuperable). Si ya existe el nombre, agrega el sufijo " <unix-timestamp>".
/// Devuelve el tamaño movido. Nunca se sigue un symlink: se mueve el link.
pub fn move_to_trash_in(path: &Path, trash_dir: &Path) -> Result<u64, String> {
    let size = entry_size(path);
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| format!("cannot move {} to the Trash: invalid file name", path.display()))?;

    // La papelera (falsa, en tests) puede no existir todavía.
    std::fs::create_dir_all(trash_dir)
        .map_err(|e| format!("cannot create the Trash folder {}: {e}", trash_dir.display()))?;

    let mut target = trash_dir.join(name);
    if target.symlink_metadata().is_ok() {
        // Colisión de nombre: sufijo " <unix-timestamp>" (+1 s si choca otra vez).
        let mut stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or_default();
        loop {
            target = trash_dir.join(format!("{name} {stamp}"));
            if target.symlink_metadata().is_err() {
                break;
            }
            stamp += 1;
        }
    }

    // Solo rename: atómico y en el mismo volumen. Nunca remove_dir_all/copias.
    std::fs::rename(path, &target).map_err(|e| {
        format!(
            "cannot move {} to the Trash: {e}. If it is on another volume, move it manually.",
            path.display()
        )
    })?;
    Ok(size)
}

/// Guarda de seguridad: se aplica SIEMPRE antes de mover un residuo.
/// Rechaza home, /, /Applications, ~/Applications, ~/Library, /Library,
/// cualquier directorio raíz de búsqueda y rutas con menos de 4 componentes.
fn is_safe_target(path: &Path, user_lib: &Path) -> Result<(), String> {
    if path.components().count() < 4 {
        return Err(format!("refusing to delete {}: path is too shallow", path.display()));
    }
    let home = user_lib.parent().unwrap_or(user_lib);
    let direct_forbidden = [
        home.to_path_buf(),
        PathBuf::from("/"),
        PathBuf::from("/Applications"),
        home.join("Applications"),
        user_lib.to_path_buf(),
        PathBuf::from("/Library"),
    ];
    let is_forbidden = direct_forbidden.iter().any(|p| p == path)
        || ROOT_DIR_NAMES
            .iter()
            .any(|d| user_lib.join(d) == path || Path::new("/Library").join(d) == path);
    if is_forbidden {
        return Err(format!(
            "refusing to delete {}: this is a system location, not an app residue",
            path.display()
        ));
    }
    Ok(())
}

/// Mueve `path` a la papelera y arma el CleanReport (ok o error).
fn trash_report(path: &Path, trash: &Path, label: String) -> CleanReport {
    let id = path.to_string_lossy().into_owned();
    match move_to_trash_in(path, trash) {
        Ok(bytes) => CleanReport {
            id,
            label,
            freed_bytes: bytes,
            ok: true,
            error: None,
        },
        Err(e) => CleanReport {
            id,
            label,
            freed_bytes: 0,
            ok: false,
            error: Some(e),
        },
    }
}

/// Nombre de archivo de una ruta (para el label del reporte).
fn label_of(path: &str) -> String {
    Path::new(path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(path)
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Directorio temporal obligatorio: NUNCA se toca un archivo real del usuario.
    /// Un árbol por test: cargo usa el nombre del test como nombre del hilo, así
    /// los tests en paralelo no se borran el árbol entre sí.
    fn test_root() -> PathBuf {
        let thread = std::thread::current()
            .name()
            .unwrap_or("anon")
            .replace("::", "-");
        std::env::temp_dir().join(format!(
            "shift-tools-resid-test-{}-{}",
            std::process::id(),
            thread
        ))
    }

    /// Resetea el árbol de prueba y devuelve los "Library" falsos (home y /Library).
    fn fresh_library() -> (PathBuf, PathBuf) {
        let root = test_root();
        let _ = std::fs::remove_dir_all(&root);
        let user_lib = root.join("home/Library");
        let system_lib = root.join("system/Library");
        mkdirs(&user_lib);
        mkdirs(&system_lib);
        (user_lib, system_lib)
    }

    fn mkdirs(path: &Path) {
        std::fs::create_dir_all(path).unwrap();
    }

    fn mkfile(path: &Path, bytes: usize) {
        mkdirs(path.parent().unwrap());
        std::fs::write(path, vec![b'x'; bytes]).unwrap();
    }

    fn find_residue<'a>(residues: &'a [Residue], path: &Path) -> Option<&'a Residue> {
        residues.iter().find(|r| Path::new(&r.path) == path)
    }

    fn fake_app(bundle_id: Option<&str>, name: &str) -> InstalledApp {
        InstalledApp {
            name: name.to_string(),
            bundle_id: bundle_id.map(str::to_string),
            version: Some("1.0".to_string()),
            path: "/Applications/Foo.app".to_string(),
            size_bytes: 0,
            source: "applications".to_string(),
            protected: false,
            protected_reason: None,
            running: false,
            mas: false,
        }
    }

    /// (a) Coincidencias exactas por bundle id => high; decoys por subcadena NO.
    #[test]
    fn find_residues_in_high_exact_matches_and_no_decoys() {
        let (user_lib, system_lib) = fresh_library();
        let id = "com.foo.app";

        // Residuos exactos por bundle id.
        mkfile(&user_lib.join("Preferences/com.foo.app.plist"), 10);
        mkfile(
            &user_lib.join("Preferences/ByHost/com.foo.app.00112233-4455-6677-8899-AABBCCDDEEFF.plist"),
            5,
        );
        mkdirs(&user_lib.join("Application Support/com.foo.app"));
        mkfile(&user_lib.join("Application Support/com.foo.app/data.db"), 200);
        mkdirs(&user_lib.join("Caches/com.foo.app"));
        mkfile(&user_lib.join("Caches/com.foo.app/cache.bin"), 50);
        mkdirs(&user_lib.join("Containers/com.foo.app"));
        mkdirs(&user_lib.join("Group Containers/ABCDE12345.com.foo.app"));
        mkdirs(&user_lib.join("Group Containers/group.com.foo.app"));
        mkdirs(&user_lib.join("Saved Application State/com.foo.app.savedState"));
        mkfile(&user_lib.join("LaunchAgents/com.foo.app.plist"), 3);
        mkfile(&system_lib.join("LaunchDaemons/com.foo.app.plist"), 7);

        // Decoys: por subcadena NUNCA se coincide.
        mkfile(&user_lib.join("Preferences/com.foo.app2.plist"), 1);
        mkdirs(&user_lib.join("Application Support/com.foo.application"));
        mkdirs(&user_lib.join("Caches/com.foo.appX"));

        let residues = find_residues_in(&user_lib, &system_lib, Some(id), "Foo App");

        for (rel, kind) in [
            ("Preferences/com.foo.app.plist", "preferences"),
            (
                "Preferences/ByHost/com.foo.app.00112233-4455-6677-8899-AABBCCDDEEFF.plist",
                "preferences",
            ),
            ("Application Support/com.foo.app", "app-support"),
            ("Caches/com.foo.app", "caches"),
            ("Containers/com.foo.app", "container"),
            ("Group Containers/ABCDE12345.com.foo.app", "group-container"),
            ("Group Containers/group.com.foo.app", "group-container"),
            ("Saved Application State/com.foo.app.savedState", "saved-state"),
            ("LaunchAgents/com.foo.app.plist", "launch-agent"),
        ] {
            let res = find_residue(&residues, &user_lib.join(rel))
                .unwrap_or_else(|| panic!("falta el residuo exacto {rel}"));
            assert_eq!(res.confidence, "high", "{rel}");
            assert_eq!(res.reason, "bundle id match", "{rel}");
            assert_eq!(res.kind, kind, "{rel}");
            assert!(!res.needs_admin, "{rel}");
        }

        // LaunchDaemons vive en el /Library falso: necesita admin.
        let daemon =
            find_residue(&residues, &system_lib.join("LaunchDaemons/com.foo.app.plist"))
                .expect("falta el LaunchDaemon");
        assert_eq!((daemon.confidence.as_str(), daemon.kind.as_str()), ("high", "launch-agent"));
        assert!(daemon.needs_admin);

        // Decoys ausentes.
        assert!(find_residue(&residues, &user_lib.join("Preferences/com.foo.app2.plist")).is_none());
        assert!(find_residue(&residues, &user_lib.join("Application Support/com.foo.application")).is_none());
        assert!(find_residue(&residues, &user_lib.join("Caches/com.foo.appX")).is_none());

        // 10 residuos exactos y nada más, todos high.
        assert_eq!(residues.len(), 10);
        assert!(residues.iter().all(|r| r.confidence == "high"));
        // Orden: high primero (todos lo son) y tamaño descendente.
        assert!(residues.windows(2).all(|w| w[0].size_bytes >= w[1].size_bytes));
        assert_eq!(
            Path::new(&residues[0].path),
            user_lib.join("Application Support/com.foo.app")
        );
    }

    /// (b) Prefijo `<id>.` (helpers) => medium, nunca preseleccionado.
    #[test]
    fn find_residues_in_prefix_match_is_medium() {
        let (user_lib, system_lib) = fresh_library();

        // Helpers del mismo desarrollador: prefijo `<id>.` exacto.
        mkdirs(&user_lib.join("Application Support/com.foo.app.helper"));
        mkfile(&user_lib.join("Preferences/com.foo.app.helper.plist"), 4);
        mkfile(&user_lib.join("LaunchAgents/com.foo.app.ShipIt.plist"), 2);
        // Prefijos parecidos pero de OTRA app: no deben colar.
        mkdirs(&user_lib.join("Caches/com.foo.application"));
        mkdirs(&user_lib.join("Caches/com.foo.app2"));

        // app_name corto (<4): así solo se prueba la coincidencia por prefijo.
        let residues = find_residues_in(&user_lib, &system_lib, Some("com.foo.app"), "Foo");

        for rel in [
            "Application Support/com.foo.app.helper",
            "Preferences/com.foo.app.helper.plist",
            "LaunchAgents/com.foo.app.ShipIt.plist",
        ] {
            let res = find_residue(&residues, &user_lib.join(rel))
                .unwrap_or_else(|| panic!("falta el residuo por prefijo {rel}"));
            assert_eq!(res.confidence, "medium", "{rel}");
            assert_eq!(res.reason, "related bundle id (shared prefix)", "{rel}");
        }

        assert!(find_residue(&residues, &user_lib.join("Caches/com.foo.application")).is_none());
        assert!(find_residue(&residues, &user_lib.join("Caches/com.foo.app2")).is_none());
        assert_eq!(residues.len(), 3);
        // Sin highs, el orden cae al tamaño descendente.
        assert!(residues.windows(2).all(|w| w[0].size_bytes >= w[1].size_bytes));
    }

    /// (c) Nombre exacto de la app => medium; nombres genéricos y cortos, no.
    #[test]
    fn find_residues_in_name_match_is_medium_and_skips_generic_names() {
        let (user_lib, system_lib) = fresh_library();

        // Coincidencia por nombre exacto (case-insensitive), sin bundle id.
        mkdirs(&user_lib.join("Application Support/Zeta"));
        mkdirs(&user_lib.join("Caches/zeta"));
        mkfile(&user_lib.join("Preferences/Zeta.plist"), 8);
        // Carpeta con otro nombre: fuera.
        mkdirs(&user_lib.join("Logs/Other"));

        let residues = find_residues_in(&user_lib, &system_lib, None, "Zeta");
        assert_eq!(residues.len(), 3);
        for res in &residues {
            assert_eq!(res.confidence, "medium");
            assert_eq!(res.reason, "name match");
            assert!(!res.needs_admin);
        }
        assert!(find_residue(&residues, &user_lib.join("Logs/Other")).is_none());

        // Nombres genéricos: "Notes" jamás coincide por nombre.
        let (user_lib2, system_lib2) = fresh_library();
        mkdirs(&user_lib2.join("Application Support/Notes"));
        mkfile(&user_lib2.join("Preferences/Notes.plist"), 1);
        assert!(find_residues_in(&user_lib2, &system_lib2, None, "Notes").is_empty());

        // Menos de 4 caracteres: tampoco.
        mkdirs(&user_lib2.join("Application Support/abc"));
        assert!(find_residues_in(&user_lib2, &system_lib2, None, "abc").is_empty());
    }

    /// (d) com.apple.* => vector vacío.
    #[test]
    fn find_residues_in_skips_apple_bundles() {
        let (user_lib, system_lib) = fresh_library();
        mkdirs(&user_lib.join("Application Support/com.apple.Safari"));
        mkfile(&user_lib.join("Preferences/com.apple.Safari.plist"), 9);

        // Aunque existan los residuos, com.apple.* no devuelve nada.
        assert!(find_residues_in(&user_lib, &system_lib, Some("com.apple.Safari"), "Safari").is_empty());

        // El wrapper público respeta la misma regla.
        assert!(find_residues(&fake_app(Some("com.apple.Notes"), "Notes")).is_empty());
    }

    /// (e) La guarda rechaza home, ~/Library, raíces de búsqueda y rutas cortas.
    #[test]
    fn is_safe_target_rejects_roots_and_short_paths() {
        let (user_lib, _) = fresh_library();
        let fake_home = user_lib.parent().unwrap().to_path_buf();

        let forbidden = [
            fake_home.clone(),
            user_lib.clone(),
            user_lib.join("Caches"),
            user_lib.join("Application Support"),
            user_lib.join("Group Containers"),
            PathBuf::from("/Applications"),
            PathBuf::from("/Library"),
            PathBuf::from("/Library/LaunchDaemons"),
            PathBuf::from("/"),
            PathBuf::from("/tmp/x"), // 3 componentes
            PathBuf::from("/a/b"),   // 3 componentes
        ];
        for bad in &forbidden {
            assert!(is_safe_target(bad, &user_lib).is_err(), "debería rechazar {}", bad.display());
        }

        // Un residuo real bajo ~/Library/Caches pasa la guardia.
        assert!(is_safe_target(&user_lib.join("Caches/com.foo.app"), &user_lib).is_ok());
    }

    /// (f) Mover a la papelera mueve el directorio entero, choca con nombre
    /// único y el origen desaparece (sin copias, sin borrados).
    #[test]
    fn move_to_trash_in_moves_dir_handles_collision_and_keeps_files() {
        let root = test_root();
        let _ = std::fs::remove_dir_all(&root);
        let src = root.join("origin");
        let trash = root.join("trash");
        mkdirs(&src);
        mkfile(&src.join("a.bin"), 40);
        mkfile(&src.join("b.bin"), 60);

        // 1er movimiento: la papelera ni existía; se crea y se mueve el dir.
        let moved = move_to_trash_in(&src, &trash).unwrap();
        assert_eq!(moved, 100);
        assert!(!src.exists(), "el origen ya no existe");
        assert!(trash.join("origin/a.bin").exists());
        assert!(trash.join("origin/b.bin").exists());

        // Colisión de nombre: sufijo " <unix-timestamp>".
        mkdirs(&src);
        mkfile(&src.join("c.bin"), 10);
        let moved_again = move_to_trash_in(&src, &trash).unwrap();
        assert_eq!(moved_again, 10);
        assert!(!src.exists());
        let names: Vec<String> = std::fs::read_dir(&trash)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names.len(), 2, "papelera: {names:?}");
        assert!(names.iter().any(|n| n == "origin"));
        assert!(
            names.iter().any(|n| n.starts_with("origin ") && n != "origin"),
            "sufijo de colisión: {names:?}"
        );
        // El primer lote sigue intacto.
        assert!(trash.join("origin/a.bin").exists());

        let _ = std::fs::remove_dir_all(&root);
    }

    /// (g) Un symlink que apunta a otra carpeta NO se sigue: se lista con
    /// tamaño 0, se mueve el link tal cual y el destino queda intacto.
    #[test]
    fn symlinks_are_never_followed_when_sizing_or_moving() {
        let (user_lib, system_lib) = fresh_library();
        let real = user_lib.join("Application Support/real-storage");
        mkdirs(&real);
        mkfile(&real.join("data.bin"), 500);
        let link = user_lib.join("Application Support/com.foo.app");
        std::os::unix::fs::symlink(&real, &link).unwrap();

        // El scan encuentra el link (coincide por id) pero pesa 0.
        let residues = find_residues_in(&user_lib, &system_lib, Some("com.foo.app"), "Foo");
        let res = find_residue(&residues, &link).expect("el symlink debe listarse");
        assert_eq!(res.confidence, "high");
        assert_eq!(res.size_bytes, 0, "un symlink nunca se sigue ni se pesa");

        // Mover el link NO toca su destino.
        let trash = test_root().join("trash");
        let moved = move_to_trash_in(&link, &trash).unwrap();
        assert_eq!(moved, 0);
        assert!(link.symlink_metadata().is_err(), "el link salió de su sitio");
        assert!(real.join("data.bin").exists(), "el destino del symlink queda intacto");
        assert!(
            trash.join("com.foo.app").symlink_metadata().unwrap().file_type().is_symlink(),
            "en la papelera quedó el link, no una copia"
        );

        let _ = std::fs::remove_dir_all(test_root());
    }

    /// E2E contra el HOME REAL con una app señuelo propia (bundle id
    /// `com.shifttest.dummyuninstall`). Verifica que `uninstall` mueve solo lo
    /// pedido y reconocido, y que un archivo ajeno o de confianza media queda
    /// intacto. Es `#[ignore]` porque toca ~/Applications y ~/Library:
    /// `cargo test --lib e2e_real_home -- --ignored --test-threads=1`
    #[test]
    #[ignore]
    fn e2e_real_home_uninstall_moves_only_what_was_asked() {
        const ID: &str = "com.shifttest.dummyuninstall";
        const NAME: &str = "ShiftDummyUninstall";
        let home = util::home();
        let lib = home.join("Library");
        let app = home.join(format!("Applications/{NAME}.app"));
        let plist = app.join("Contents/Info.plist");
        let high_cache = lib.join(format!("Caches/{ID}"));
        let high_pref = lib.join(format!("Preferences/{ID}.plist"));
        let medium_prefix = lib.join(format!("Caches/{ID}.helper"));
        let medium_name = lib.join(format!("Application Support/{NAME}"));
        let decoy = lib.join("Preferences/com.shifttest.otherapp.plist");
        let trash = home.join(".Trash");

        let cleanup = || {
            for p in [&app, &high_cache, &medium_prefix, &medium_name] {
                let _ = std::fs::remove_dir_all(p);
            }
            for p in [&high_pref, &decoy] {
                let _ = std::fs::remove_file(p);
            }
            if let Ok(entries) = std::fs::read_dir(&trash) {
                for e in entries.flatten() {
                    let n = e.file_name().to_string_lossy().into_owned();
                    if n.starts_with(ID) || n.starts_with(NAME) || n.starts_with("com.shifttest.otherapp") {
                        let _ = std::fs::remove_dir_all(e.path()).or_else(|_| std::fs::remove_file(e.path()));
                    }
                }
            }
        };
        cleanup();

        mkfile(
            &plist,
            0,
        );
        std::fs::write(
            &plist,
            format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?><!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\"><plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>{ID}</string><key>CFBundleName</key><string>{NAME}</string><key>CFBundleShortVersionString</key><string>1.0</string></dict></plist>"
            ),
        )
        .unwrap();
        mkfile(&high_cache.join("c.bin"), 100);
        mkfile(&high_pref, 10);
        mkfile(&medium_prefix.join("h.bin"), 10);
        mkfile(&medium_name.join("n.bin"), 10);
        mkfile(&decoy, 10);

        let inspected = super::super::apps::inspect_app(&app).expect("inspect dummy app");
        assert_eq!(inspected.bundle_id.as_deref(), Some(ID));
        let found = find_residues(&inspected);
        let conf = |p: &Path| found.iter().find(|r| Path::new(&r.path) == p).map(|r| r.confidence.clone());
        assert_eq!(conf(&high_cache).as_deref(), Some("high"));
        assert_eq!(conf(&high_pref).as_deref(), Some("high"));
        assert_eq!(conf(&medium_prefix).as_deref(), Some("medium"));
        assert_eq!(conf(&medium_name).as_deref(), Some("medium"));
        assert_eq!(conf(&decoy), None, "una app ajena nunca es residuo");

        let req = vec![
            high_cache.to_string_lossy().into_owned(),
            high_pref.to_string_lossy().into_owned(),
            decoy.to_string_lossy().into_owned(), // no reconocido => debe rechazarse
            lib.join("Caches").to_string_lossy().into_owned(), // raíz => debe rechazarse
        ];
        let reports = uninstall(&app, &req, true).expect("uninstall");
        let ok: Vec<_> = reports.iter().filter(|r| r.ok).collect();
        let bad: Vec<_> = reports.iter().filter(|r| !r.ok).collect();

        let still = (
            app.exists(),
            high_cache.exists(),
            high_pref.exists(),
            medium_prefix.exists(),
            medium_name.exists(),
            decoy.exists(),
            lib.join("Caches").is_dir(),
        );
        let in_trash = trash.join(format!("{NAME}.app")).exists() && trash.join(ID).exists();
        cleanup();

        assert_eq!(ok.len(), 3, "app + 2 residuos high: {reports:?}", reports = reports.iter().map(|r| (&r.id, r.ok, &r.error)).collect::<Vec<_>>());
        assert_eq!(bad.len(), 2, "señuelo y raíz rechazados");
        assert_eq!(still, (false, false, false, true, true, true, true), "solo se movió lo pedido y reconocido");
        assert!(in_trash, "lo movido quedó en ~/.Trash");
    }
}
