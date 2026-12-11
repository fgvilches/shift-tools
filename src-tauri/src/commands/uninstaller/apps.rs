//! Escaneo de apps instaladas de macOS (.app bundles) para el desinstalador:
//! /Applications, ~/Applications y /Applications/Utilities (más un nivel de
//! subcarpetas tipo /Applications/Setapp/X.app). Lee Info.plist con `plutil`,
//! calcula tamaños en paralelo y clasifica las apps protegidas.

use super::InstalledApp;
use crate::util;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

/// Bundle id de esta misma app: el desinstalador nunca debe ofrecerla.
pub const OWN_BUNDLE_ID: &str = "com.shift.tools";

/// Máximo de hilos para calcular tamaños en paralelo.
const SIZE_WORKERS: usize = 8;

/// Raíces escaneadas (el `source` de cada app se deriva de su ruta).
fn roots() -> Vec<PathBuf> {
    vec![
        PathBuf::from("/Applications"),
        util::home().join("Applications"),
        PathBuf::from("/Applications/Utilities"),
    ]
}

/// `source` según la ruta del bundle (contrato de mod.rs).
fn source_for_path(path: &Path) -> String {
    if path.starts_with("/Applications/Utilities") {
        "utilities".to_string()
    } else if path.starts_with(util::home().join("Applications")) {
        "user-applications".to_string()
    } else {
        // /Applications y cualquier otra ruta (p. ej. el .app falso de tests).
        "applications".to_string()
    }
}

/// true si el nombre del archivo termina en ".app".
fn is_app_bundle_name(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.ends_with(".app"))
}

/// Escanea las tres raíces y devuelve las apps ordenadas por nombre
/// (case-insensitive). Si una app concreta falla al leerse, se salta:
/// el escaneo nunca aborta entero.
pub fn list_installed_apps() -> Result<Vec<InstalledApp>, String> {
    // 1. Candidatas: .app directos de cada raíz + un nivel de subcarpetas.
    let mut candidates: Vec<PathBuf> = Vec::new();
    for root in roots() {
        collect_apps_in(&root, &mut candidates);
    }
    // Utilities queda cubierta dos veces (raíz propia + nivel extra de
    // /Applications): dedupe por ruta.
    candidates.sort();
    candidates.dedup();

    // 2. Una única llamada a ps para todo el escaneo.
    let ps_output = util::run_lossy("ps", &["-axo", "comm="]);
    let ps_shared = ps_output.as_str();

    // 3. Inspección; las candidatas rotas se omiten.
    let mut apps: Vec<InstalledApp> = candidates
        .iter()
        .filter_map(|path| inspect_with_ps(path, Some(ps_shared)).ok())
        .collect();

    // 4. Tamaños en paralelo (inspect_with_ps los deja en 0 a propósito).
    let paths: Vec<PathBuf> = apps.iter().map(|a| PathBuf::from(&a.path)).collect();
    let sizes = compute_sizes_parallel(&paths);
    for (app, size) in apps.iter_mut().zip(sizes) {
        app.size_bytes = size;
    }

    // 5. Orden por nombre case-insensitive.
    apps.sort_by_cached_key(|a| a.name.to_lowercase());
    Ok(apps)
}

/// Añade a `out` los .app directos de `root` y, dentro de las subcarpetas que
/// no son .app, un nivel más (p. ej. /Applications/Setapp/X.app).
fn collect_apps_in(root: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return; // raíz inexistente o ilegible: se ignora sin abortar
    };
    let mut level1: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    level1.sort();
    for entry in level1 {
        if !entry.is_dir() {
            continue;
        }
        if is_app_bundle_name(&entry) {
            out.push(entry);
            continue;
        }
        // Subcarpeta normal (Setapp, Adobe, Utilities...): un solo nivel dentro.
        if let Ok(inner) = std::fs::read_dir(&entry) {
            let mut level2: Vec<PathBuf> = inner.flatten().map(|e| e.path()).collect();
            level2.sort();
            out.extend(level2.into_iter().filter(|p| p.is_dir() && is_app_bundle_name(p)));
        }
    }
}

/// Tamaños con `util::dir_size` en paralelo usando std::thread::scope
/// (máx SIZE_WORKERS hilos) y un contador atómico como cola de trabajo.
fn compute_sizes_parallel(paths: &[PathBuf]) -> Vec<u64> {
    let mut sizes = vec![0u64; paths.len()];
    if paths.is_empty() {
        return sizes;
    }
    let next = AtomicUsize::new(0);
    let worker_count = paths.len().min(SIZE_WORKERS);
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..worker_count)
            .map(|_| {
                scope.spawn(|| {
                    let mut done: Vec<(usize, u64)> = Vec::new();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        if i >= paths.len() {
                            break;
                        }
                        done.push((i, util::dir_size(&paths[i])));
                    }
                    done
                })
            })
            .collect();
        for handle in handles {
            if let Ok(pairs) = handle.join() {
                for (i, size) in pairs {
                    sizes[i] = size;
                }
            }
        }
    });
    sizes
}

/// Lee un único .app: Info.plist (vía plutil), source, protección, MAS y si
/// está en ejecución. Tamaño en serie: para un solo bundle no compensa
/// paralelizar.
pub fn inspect_app(path: &Path) -> Result<InstalledApp, String> {
    let mut app = inspect_with_ps(path, None)?;
    app.size_bytes = util::dir_size(path);
    Ok(app)
}

/// Núcleo de `inspect_app`. El tamaño lo rellena el llamador (aquí va en 0):
/// `list_installed_apps` lo calcula en paralelo y `inspect_app` en serie.
/// `ps_output`:
/// - `Some(ps)`: reutiliza la salida de ps del escaneo masivo (una sola
///   llamada para todas las apps).
/// - `None`: `running` se consulta con el helper público `is_running`.
fn inspect_with_ps(path: &Path, ps_output: Option<&str>) -> Result<InstalledApp, String> {
    // Contrato del bundle: existe, es directorio y termina en .app.
    if !path.exists() {
        return Err(format!("app not found: {}", path.display()));
    }
    if !path.is_dir() {
        return Err(format!("not an app bundle: {}", path.display()));
    }
    if !is_app_bundle_name(path) {
        return Err(format!(
            "not an app bundle (missing .app suffix): {}",
            path.display()
        ));
    }

    // Info.plist convertida a JSON con plutil; el parseo puro vive aparte.
    let plist = path.join("Contents").join("Info.plist");
    if !plist.exists() {
        return Err(format!("missing Info.plist: {}", plist.display()));
    }
    let plist_arg = plist.to_string_lossy().into_owned();
    let json = util::run("plutil", &["-convert", "json", "-o", "-", plist_arg.as_str()])?;
    let (bundle_id, plist_name, version) = parse_info_json(&json);

    // Fallback de nombre: nombre del archivo sin .app.
    let file_stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = if plist_name.is_empty() {
        file_stem
    } else {
        plist_name
    };

    let running = match ps_output {
        Some(ps) => is_running_in_ps(ps, path),
        None => is_running(path),
    };
    let protection = classify_protection(bundle_id.as_deref(), path);

    Ok(InstalledApp {
        name,
        bundle_id,
        version,
        path: path.to_string_lossy().into_owned(),
        size_bytes: 0, // la rellena el llamador
        source: source_for_path(path),
        protected: protection.is_some(),
        protected_reason: protection,
        running,
        mas: path.join("Contents").join("_MASReceipt").exists(),
    })
}

/// true si algún proceso vivo arranca con `<app>/Contents/` (el ejecutable de
/// un bundle vive en Contents/MacOS). La usa residues.rs antes de borrar.
pub fn is_running(app_path: &Path) -> bool {
    let ps_output = util::run_lossy("ps", &["-axo", "comm="]);
    is_running_in_ps(&ps_output, app_path)
}

/// Puro: alguna línea de la salida de `ps -axo comm=` empieza por
/// `<app>/Contents/`.
fn is_running_in_ps(ps_output: &str, app_path: &Path) -> bool {
    let prefix = format!("{}/Contents/", app_path.display());
    ps_output
        .lines()
        .any(|line| line.trim_start().starts_with(prefix.as_str()))
}

/// Clasifica si un bundle debe bloquearse en la UI y por qué (texto corto en
/// inglés). Reglas en orden: Apple (bundle id) > /System (ruta) > esta misma
/// app > ruta real fuera de las carpetas Applications. Pura y testeable.
pub fn classify_protection(bundle_id: Option<&str>, path: &Path) -> Option<String> {
    // 1. Apps de Apple (Safari, Notes, Chess...): intocables.
    if bundle_id.is_some_and(|id| id.starts_with("com.apple.")) {
        return Some("Apple system app".to_string());
    }
    // 2. Ruta de sistema (también si un symlink resuelve hacia /System).
    let real = canonical_or_literal(path);
    if path.starts_with("/System") || real.starts_with("/System") {
        return Some("System app".to_string());
    }
    // 3. shift-tools mismo: nunca desinstalarse a sí misma.
    if bundle_id == Some(OWN_BUNDLE_ID) {
        return Some("This is shift-tools itself".to_string());
    }
    // 4. Ruta real (canonicalize) fuera de /Applications y ~/Applications.
    let home_apps = canonical_or_literal(&util::home().join("Applications"));
    if !real.starts_with("/Applications") && !real.starts_with(home_apps.as_path()) {
        return Some("Outside the Applications folders".to_string());
    }
    None
}

/// Ruta real (resuelve symlinks); si no existe, la ruta literal tal cual.
fn canonical_or_literal(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Parsea el JSON que `plutil -convert json` produce desde Info.plist. Puro.
/// Devuelve (bundle_id, nombre, versión); el nombre es CFBundleDisplayName
/// || CFBundleName y queda vacío si el plist no trae ninguno (el llamador
/// hace fallback al nombre del archivo). JSON inválido => todo vacío.
pub fn parse_info_json(json: &str) -> (Option<String>, String, Option<String>) {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(json) else {
        return (None, String::new(), None);
    };
    (
        nonempty_string(&value, "CFBundleIdentifier"),
        nonempty_string(&value, "CFBundleDisplayName")
            .or_else(|| nonempty_string(&value, "CFBundleName"))
            .unwrap_or_default(),
        nonempty_string(&value, "CFBundleShortVersionString"),
    )
}

/// String no vacío de un key de objeto JSON (recorta espacios); otro tipo o
/// ausente => None.
fn nonempty_string(value: &serde_json::Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    /// Raíz temporal compartida por los tests de este proceso.
    fn temp_base() -> PathBuf {
        std::env::temp_dir().join(format!("shift-tools-apps-test-{}", std::process::id()))
    }

    /// Crea un .app falso en un directorio temporal único por llamada, para que
    /// los tests en paralelo no compartan raíz y no se borren el plist entre sí.
    fn make_fake_app(name: &str, plist_xml: Option<&str>) -> PathBuf {
        static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let app = temp_base().join(format!("case-{n}")).join(name);
        let contents = app.join("Contents");
        fs::create_dir_all(&contents).expect("crear .app falso");
        if let Some(xml) = plist_xml {
            fs::write(contents.join("Info.plist"), xml).expect("escribir Info.plist");
        }
        app
    }

    /// Borra el .app falso, su directorio de caso y la raíz temporal (si quedaron vacíos).
    fn cleanup(app: &Path) {
        let case_dir = app.parent().map(Path::to_path_buf);
        let _ = fs::remove_dir_all(app);
        if let Some(dir) = case_dir {
            let _ = fs::remove_dir(dir);
        }
        let _ = fs::remove_dir(temp_base());
    }

    const PLIST_FULL: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key>
    <string>com.example.fakeapp</string>
    <key>CFBundleName</key>
    <string>FakeName</string>
    <key>CFBundleShortVersionString</key>
    <string>1.2.3</string>
</dict>
</plist>
"#;

    const PLIST_NO_NAME: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key>
    <string>com.example.noname</string>
</dict>
</plist>
"#;

    #[test]
    fn inspect_app_reads_plist_with_real_plutil() {
        let app = make_fake_app("FakeApp.app", Some(PLIST_FULL));
        let result = inspect_app(&app);
        cleanup(&app);
        let info = result.expect("inspect_app debe funcionar con un .app válido");
        assert_eq!(info.name, "FakeName");
        assert_eq!(info.bundle_id.as_deref(), Some("com.example.fakeapp"));
        assert_eq!(info.version.as_deref(), Some("1.2.3"));
        assert!(info.path.ends_with("FakeApp.app"));
        assert!(info.size_bytes > 0, "dir_size debe contar el plist");
        assert_eq!(info.source, "applications", "ruta desconocida => fallback");
        assert!(!info.mas);
        assert!(!info.running, "el .app falso no tiene procesos vivos");
        // Vive en un tmp: aplica la regla de ruta real fuera de Applications.
        assert!(info.protected);
        assert_eq!(
            info.protected_reason.as_deref(),
            Some("Outside the Applications folders")
        );
    }

    #[test]
    fn inspect_app_falls_back_to_file_name_without_bundle_name() {
        let app = make_fake_app("NoName.app", Some(PLIST_NO_NAME));
        let result = inspect_app(&app);
        cleanup(&app);
        let info = result.expect("un plist sin CFBundleName no debe romper inspect_app");
        assert_eq!(info.name, "NoName", "fallback: nombre del archivo sin .app");
        assert_eq!(info.bundle_id.as_deref(), Some("com.example.noname"));
        assert_eq!(info.version, None);
    }

    #[test]
    fn inspect_app_detects_mas_receipt() {
        let app = make_fake_app("MasApp.app", Some(PLIST_FULL));
        fs::write(app.join("Contents").join("_MASReceipt"), b"receipt")
            .expect("escribir _MASReceipt");
        let result = inspect_app(&app);
        cleanup(&app);
        assert!(result.expect("inspect_app").mas);
    }

    #[test]
    fn inspect_app_rejects_invalid_bundles() {
        // .app sin Info.plist: Err, sin panic.
        let app = make_fake_app("Empty.app", None);
        let no_plist = inspect_app(&app);
        cleanup(&app);
        assert!(no_plist.is_err(), "un .app sin Info.plist debe dar Err");

        // Ruta inexistente.
        assert!(inspect_app(Path::new("/Applications/NoExisteZz999.app")).is_err());
        // Directorio que no termina en .app.
        let plain = temp_base().join("plain-dir");
        fs::create_dir_all(&plain).expect("crear directorio plano");
        let no_suffix = inspect_app(&plain);
        let _ = fs::remove_dir_all(&plain);
        assert!(no_suffix.is_err(), "sin sufijo .app debe dar Err");
    }

    #[test]
    fn parse_info_json_is_pure_and_survives_garbage() {
        // CFBundleDisplayName manda sobre CFBundleName.
        let (id, name, version) = parse_info_json(
            r#"{"CFBundleIdentifier":"x.y.z","CFBundleName":"Bundle","CFBundleDisplayName":"Display","CFBundleShortVersionString":"9.9"}"#,
        );
        assert_eq!(id.as_deref(), Some("x.y.z"));
        assert_eq!(name, "Display");
        assert_eq!(version.as_deref(), Some("9.9"));

        // Sin display name: usa CFBundleName.
        let (_, name, _) = parse_info_json(r#"{"CFBundleName":"Bundle"}"#);
        assert_eq!(name, "Bundle");

        // Sin ninguno de los dos: nombre vacío (fallback del llamador).
        let (id, name, version) = parse_info_json(r#"{"CFBundleIdentifier":"  "}"#);
        assert_eq!(id, None, "ids vacíos o con espacios se descartan");
        assert_eq!(name, "");
        assert_eq!(version, None);

        // JSON inválido y tipos raros: sin panic.
        let (id, name, version) = parse_info_json("esto no es json");
        assert_eq!((id, name.as_str(), version), (None, "", None));
        let (id, name, version) = parse_info_json(r#"{"CFBundleIdentifier":42}"#);
        assert_eq!((id, name.as_str(), version), (None, "", None));
    }

    #[test]
    fn classify_protection_covers_all_rules() {
        // 1. Apple por bundle id, aunque viva en /Applications.
        assert_eq!(
            classify_protection(Some("com.apple.Safari"), Path::new("/Applications/Safari.app")),
            Some("Apple system app".to_string())
        );
        // 2. Ruta de sistema.
        assert_eq!(
            classify_protection(None, Path::new("/System/Applications/X.app")),
            Some("System app".to_string())
        );
        // 3. shift-tools mismo.
        assert_eq!(
            classify_protection(Some(OWN_BUNDLE_ID), Path::new("/Applications/shift-tools.app")),
            Some("This is shift-tools itself".to_string())
        );
        // 4. App normal en /Applications o ~/Applications: sin protección.
        assert_eq!(
            classify_protection(Some("com.example.normal"), Path::new("/Applications/ZzNormal.app")),
            None
        );
        assert_eq!(
            classify_protection(
                Some("com.example.normal"),
                &util::home().join("Applications/Foo.app")
            ),
            None
        );
        // 5. Ruta real fuera de Applications (directorio temporal existente).
        let outside = make_fake_app("Outside.app", Some(PLIST_FULL));
        let reason = classify_protection(Some("com.example.outside"), &outside);
        cleanup(&outside);
        assert_eq!(reason, Some("Outside the Applications folders".to_string()));
    }

    #[test]
    fn running_detection_matches_contents_prefix() {
        let ps = "/Applications/Thing.app/Contents/MacOS/Thing\n\
                  /usr/sbin/cfprefsd\n\
                  /Applications/Other.app/Contents/MacOS/Other\n";
        assert!(is_running_in_ps(ps, Path::new("/Applications/Thing.app")));
        // Prefijo parcial: no es match.
        assert!(!is_running_in_ps(ps, Path::new("/Applications/Th.app")));
        assert!(!is_running_in_ps(ps, Path::new("/Applications/Nope.app")));
        // El helper público también debe responder (ps real).
        assert!(!is_running(Path::new("/Applications/NopeZz999.app")));
    }

    #[test]
    fn parallel_sizes_cover_every_path() {
        // 12 directorios => 8 hilos de trabajo repartidos por el contador.
        let base = temp_base().join("sizes");
        fs::create_dir_all(&base).expect("crear base de tamaños");
        let mut paths = Vec::new();
        for i in 0..12 {
            let dir = base.join(format!("d{i}"));
            fs::create_dir_all(&dir).expect("crear dir de tamaño");
            fs::write(dir.join("blob.bin"), vec![0u8; 100]).expect("escribir blob");
            paths.push(dir);
        }
        let sizes = compute_sizes_parallel(&paths);
        // Solo su propio subárbol: los demás tests en paralelo usan la misma raíz.
        let _ = fs::remove_dir_all(&base);
        assert_eq!(sizes.len(), paths.len());
        assert!(
            sizes.iter().all(|&s| s >= 100),
            "cada tamaño debe incluir su blob de 100 bytes: {sizes:?}"
        );
    }

    #[test]
    fn list_installed_apps_smoke() {
        let apps = list_installed_apps().expect("el escaneo no debe fallar");
        for app in &apps {
            assert!(app.path.ends_with(".app"), "ruta sin sufijo .app: {}", app.path);
        }
        // Sin duplicados (Utilities se cubre por dos vías).
        let mut paths: Vec<&str> = apps.iter().map(|a| a.path.as_str()).collect();
        let total = paths.len();
        paths.sort_unstable();
        paths.dedup();
        assert_eq!(paths.len(), total, "no debe haber rutas duplicadas");
        // Orden por nombre case-insensitive.
        for pair in apps.windows(2) {
            assert!(
                pair[0].name.to_lowercase() <= pair[1].name.to_lowercase(),
                "no ordenado: '{}' antes de '{}'",
                pair[0].name,
                pair[1].name
            );
        }
    }
}
