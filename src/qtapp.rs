//! Application Qt créée en C++ (cpp/app.h) : cxx-qt-lib n'expose ni QApplication ni ces appels statiques.
#[cxx_qt::bridge]
pub mod ffi {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;

        include!(<QtCore/QObject>);
        type QObject = cxx_qt::QObject;

        include!("app.h");
        type QApplication;

        /// Avant l'application : Qt WebEngine, et l'id de l'app (fichier .desktop, icône sous Wayland).
        fn vigie_prepare();
        /// L'application (nom affiché).
        fn vigie_application() -> UniquePtr<QApplication>;
        /// Thème du système sombre (après l'application).
        fn vigie_system_dark() -> bool;
        /// Icône des fenêtres : les PNG de `dir`, sinon celle du thème.
        fn vigie_window_icon(dir: &QString);
        /// Certificat client `.p12` ajouté au profil web `profile` ; réponse en JSON (voir app.h).
        unsafe fn vigie_load_certificate(profile: *mut QObject, path: &QString, password: &QString) -> QString;
        /// Boucle d'événements ; renvoie le code de sortie.
        fn vigie_exec() -> i32;
    }
}
