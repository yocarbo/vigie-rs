mod backend;
mod config;
#[cfg(target_os = "linux")]
mod dbus;
mod i18n;
mod icons;
mod qtapp;
mod recipes;
mod update;

use cxx_qt_lib::{QQmlApplicationEngine, QString, QUrl};

/// Qt WebEngine embarqué (outils/qtwebengine.sh : avec VA-API, donc le H.265), chargé à la place de
/// celui du système par le RUNPATH du binaire (build.rs). Son processus web, ses ressources et son
/// module QML viennent alors du même dossier ; rien si la bibliothèque vient du système.
fn bundled_webengine() -> bool {
    let Some(dir) = config::near_exe("qtwebengine") else { return false };
    let lib = dir.join("lib").to_string_lossy().into_owned();
    let maps = std::fs::read_to_string("/proc/self/maps").unwrap_or_default();
    if !maps.lines().any(|l| l.contains(&lib) && l.contains("libQt6WebEngineCore.so")) {
        return false;
    }
    for (var, path) in [
        ("QTWEBENGINEPROCESS_PATH", "libexec/QtWebEngineProcess"),
        ("QTWEBENGINE_RESOURCES_PATH", "resources"),
        ("QTWEBENGINE_LOCALES_PATH", "translations/qtwebengine_locales"),
    ] {
        if std::env::var_os(var).is_none() {
            std::env::set_var(var, dir.join(path));
        }
    }
    let qml = dir.join("qml").to_string_lossy().into_owned();
    let imports = std::env::var("QML_IMPORT_PATH").map(|p| format!("{qml}:{p}")).unwrap_or(qml);
    std::env::set_var("QML_IMPORT_PATH", imports);
    true
}

/// Réglages lus par Chromium à son démarrage seulement (un changement demande de relancer Vigie).
fn chromium_settings(config: &config::Config) {
    let mut flags = std::env::var("QTWEBENGINE_CHROMIUM_FLAGS").unwrap_or_default();
    if bundled_webengine() {
        eprintln!("Qt WebEngine embarqué");
    }
    let policy = config.text("webrtc_ip_policy");
    if ["default_public_and_private_interfaces", "default_public_interface_only", "disable_non_proxied_udp"]
        .contains(&policy)
    {
        flags.push_str(&format!(" --force-webrtc-ip-handling-policy={policy}"));
    }
    // SharedArrayBuffer sans isolement des pages (comme la règle d'entreprise de Chrome) : WhatsApp
    // Web ne s'isole que par l'en-tête Document-Isolation-Policy, que le Chromium 134 de Qt WebEngine
    // ignore (et, activé, il y bloque ses workers) ; sans SharedArrayBuffer, pas d'appels
    // (« navigateur non pris en charge »). Un processus par site, comme Chrome, que Qt n'active pas :
    // une page ne peut ainsi mesurer (Spectre) que la mémoire de son propre site.
    flags.push_str(" --site-per-process");
    let mut features = vec!["SharedArrayBuffer"];
    if !config.flag("gpu", true) {
        flags.push_str(" --disable-gpu --disable-gpu-compositing");
    } else {
        // Vidéo décodée par la carte graphique (VA-API, dont le H.265 des caméras) : sur OpenGL,
        // celui de Qt, Chromium ne l'autorise qu'avec cette option. Sans effet sur le Qt WebEngine
        // du système, compilé sans VA-API. Pas d'encodage matériel (AcceleratedVideoEncoder) : Qt
        // WebEngine n'alloue pas les tampons d'images qu'il demande, et une image de canvas encodée
        // en H.264 fait planter Vigie (le GPU de Chromium tourne dans son processus).
        features.push("AcceleratedVideoDecodeLinuxGL");
    }
    // Une seule liste : Chromium ne garde que la dernière --enable-features.
    flags.push_str(&format!(" --enable-features={}", features.join(",")));
    std::env::set_var("QTWEBENGINE_CHROMIUM_FLAGS", flags.trim());
    // Dictionnaires du correcteur (*.bdic), générés par ./vigie-rs à partir de ceux de hunspell.
    if std::env::var_os("QTWEBENGINE_DICTIONARIES_PATH").is_none() {
        if let Some(dir) = config::near_exe("dictionaries") {
            std::env::set_var("QTWEBENGINE_DICTIONARIES_PATH", dir);
        }
    }
}

/// Thème des pages (prefers-color-scheme), que Chromium ne prend pas de Qt : celui de Vigie. Lu au
/// démarrage du moteur (premier profil), donc après l'application, qui connaît le thème du système.
// ponytail: fixé au lancement ; changer de thème demande de relancer Vigie pour les pages.
fn page_color_scheme(theme: config::Theme) {
    let dark = match theme {
        config::Theme::Dark => true,
        config::Theme::Light => false,
        config::Theme::System => qtapp::ffi::vigie_system_dark(),
    };
    if dark {
        let flags = std::env::var("QTWEBENGINE_CHROMIUM_FLAGS").unwrap_or_default();
        std::env::set_var("QTWEBENGINE_CHROMIUM_FLAGS", format!("{flags} --blink-settings=preferredColorScheme=0").trim());
    }
}

/// Vigie relancé s'il plante. Le cœur de Qt WebEngine (processus principal, moteur graphique) tourne
/// dans celui de Vigie : un plantage y emporte tous les services, contrairement à celui de la page
/// d'un service, rechargée seule (ServiceView.qml). Ce processus-ci ne fait que lancer le vrai Vigie,
/// lui passer les signaux d'arrêt et le relancer s'il plante, sauf trois fois en deux minutes.
#[cfg(target_os = "linux")]
fn supervise() {
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::sync::atomic::{AtomicI32, Ordering};
    use std::time::{Duration, Instant};
    const SUPERVISED: &str = "VIGIE_SUPERVISED";
    const STOP: [libc::c_int; 3] = [libc::SIGTERM, libc::SIGINT, libc::SIGHUP];
    static CHILD: AtomicI32 = AtomicI32::new(0);
    extern "C" fn forward(sig: libc::c_int) {
        let pid = CHILD.load(Ordering::Relaxed);
        if pid > 0 {
            unsafe { libc::kill(pid, sig) };
        }
    }
    if std::env::var_os(SUPERVISED).is_some() {
        // Ceux qu'il lance à son tour (redémarrage après une mise à jour) ont leur surveillant.
        std::env::remove_var(SUPERVISED);
        return;
    }
    let Some(exe) = update::exe() else { return };
    // Le vrai Vigie dans sa propre unité systemd, qui survit à l'une de ses pages tuée par le noyau
    // faute de mémoire (Vigie la recharge) : KDE le lance dans un service que systemd arrête alors en
    // entier (OOMPolicy=stop par défaut). Sans systemd (conteneur, ancienne version), lancé tel quel.
    const SCOPE: [&str; 6] = ["--user", "--scope", "--quiet", "--collect", "-p", "OOMPolicy=continue"];
    let scope = std::process::Command::new("systemd-run")
        .args(SCOPE)
        .arg("true")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    let mut crashes: Vec<Instant> = Vec::new();
    let mut launches = 0;
    loop {
        launches += 1;
        let mut cmd = if scope {
            let mut cmd = std::process::Command::new("systemd-run");
            let unit = format!("--unit=app-io.github.vigie_rs-{}-{launches}.scope", std::process::id());
            cmd.args(SCOPE).args(["--description=Vigie", unit.as_str(), "--"]).arg(&exe);
            cmd
        } else {
            std::process::Command::new(&exe)
        };
        cmd.args(std::env::args_os().skip(1)).env(SUPERVISED, "1");
        // Arrêté avec son surveillant, même tué sans pouvoir passer de signal (SIGKILL).
        unsafe {
            cmd.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM as libc::c_ulong);
                Ok(())
            });
        }
        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(e) if launches == 1 => return eprintln!("Vigie lancé sans surveillance : {e}"),
            Err(e) => {
                eprintln!("Vigie non relancé : {e}");
                std::process::exit(1);
            }
        };
        CHILD.store(child.id() as i32, Ordering::Relaxed);
        if launches == 1 {
            for sig in STOP {
                unsafe { libc::signal(sig, forward as *const () as libc::sighandler_t) };
            }
        }
        let status = child.wait().unwrap_or_else(|_| std::process::exit(1));
        match status.signal() {
            None => std::process::exit(status.code().unwrap_or(1)),
            Some(sig) if STOP.contains(&sig) => std::process::exit(128 + sig),
            Some(sig) => {
                crashes.retain(|t| t.elapsed() < Duration::from_secs(120));
                crashes.push(Instant::now());
                if crashes.len() >= 3 {
                    eprintln!("Vigie a planté trois fois en deux minutes (signal {sig}) : pas de relance");
                    std::process::exit(128 + sig);
                }
                eprintln!("Vigie a planté (signal {sig}) : relancé");
            }
        }
    }
}

fn main() {
    // Mise à jour dans un dossier système : relancé en administrateur par update::install.
    if let Some(code) = update::admin_install() {
        std::process::exit(code);
    }
    #[cfg(target_os = "linux")]
    supervise();
    // Déjà lancé : l'instance en cours s'affiche, celle-ci s'arrête.
    #[cfg(target_os = "linux")]
    if !dbus::claim() {
        return;
    }
    let config = config::load(&config::path()).unwrap_or_default();
    chromium_settings(&config);
    qtapp::ffi::vigie_prepare();
    let app = qtapp::ffi::vigie_application();
    page_color_scheme(config.theme);
    let icons = icons::app_icon_dir().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
    qtapp::ffi::vigie_window_icon(&QString::from(icons.as_str()));
    let mut engine = QQmlApplicationEngine::new();
    if let Some(engine) = engine.as_mut() {
        engine.load(&QUrl::from("qrc:/qt/qml/Vigie/qml/Main.qml"));
    }
    let code = qtapp::ffi::vigie_exec();
    // Le moteur QML avant l'application.
    drop(engine);
    drop(app);
    std::process::exit(code);
}
