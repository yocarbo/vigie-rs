//! Linux : instance unique, interface io.github.vigie_rs.Vigie (compteurs pour les autres
//! applications, commandes) et notifications du bureau (org.freedesktop.Notifications).
use std::{collections::HashMap, sync::Mutex, sync::OnceLock};

use cxx_qt::CxxQtThread;
use zbus::{
    blocking::Connection,
    interface,
    zvariant::{OwnedObjectPath, OwnedValue, Value},
};

use crate::backend::qobject::Backend;

pub const NAME: &str = "io.github.vigie_rs";
const PATH: &str = "/io/github/vigie_rs";
const IFACE: &str = "io.github.vigie_rs.Vigie";
const FDO: &str = "org.freedesktop.Notifications";
const FDO_PATH: &str = "/org/freedesktop/Notifications";

static CONN: OnceLock<Connection> = OnceLock::new();

/// Prend le nom D-Bus de l'app. S'il est déjà pris, affiche l'instance en cours et renvoie false.
pub fn claim() -> bool {
    // Ni remplacer une instance existante, ni se laisser remplacer par une nouvelle.
    let built = zbus::blocking::connection::Builder::session()
        .map(|b| b.allow_name_replacements(false).replace_existing_names(false))
        .and_then(|b| b.name(NAME))
        .and_then(|b| b.build());
    match built {
        Ok(conn) => {
            let _ = CONN.set(conn);
            true
        }
        Err(zbus::Error::NameTaken) => {
            if let Ok(conn) = Connection::session() {
                let _ = conn.call_method(Some(NAME), PATH, Some(IFACE), "Activate", &());
            }
            false
        }
        Err(e) => {
            eprintln!("D-Bus indisponible : {e}");
            true
        }
    }
}

struct Vigie {
    qt: Mutex<CxxQtThread<Backend>>,
    direct: u32,
    indirect: u32,
    services: Vec<(String, u32, u32)>,
    muted: bool,
}

impl Vigie {
    fn queue(&self, f: impl FnOnce(std::pin::Pin<&mut Backend>) + Send + 'static) {
        if let Ok(qt) = self.qt.lock() {
            let _ = qt.queue(f);
        }
    }
}

#[interface(name = "io.github.vigie_rs.Vigie")]
impl Vigie {
    fn toggle_window(&self) {
        self.queue(|b| b.toggle_window_requested());
    }

    /// Affiche la fenêtre (lancement d'une seconde instance).
    fn activate(&self) {
        self.queue(|b| b.show_window_requested());
    }

    fn toggle_mute(&self) {
        self.queue(|b| b.toggle_mute_requested());
    }

    fn toggle_to_talk(&self) {}

    #[zbus(property)]
    fn unread_direct_message_count(&self) -> u32 {
        self.direct
    }

    #[zbus(property)]
    fn unread_indirect_message_count(&self) -> u32 {
        self.indirect
    }

    #[zbus(property)]
    fn unread_services(&self) -> Vec<(String, u32, u32)> {
        self.services.clone()
    }

    #[zbus(property)]
    fn muted(&self) -> bool {
        self.muted
    }
}

/// Publie l'interface, et transmet les clics sur les notifications au QML.
pub fn serve(qt: CxxQtThread<Backend>) {
    let Some(conn) = CONN.get() else { return };
    let clicks = qt.clone();
    let online = qt.clone();
    let vigie = Vigie { qt: Mutex::new(qt), direct: 0, indirect: 0, services: Vec::new(), muted: false };
    // Connexion à Internet revenue (NetworkManager, état 70 : CONNECTED_GLOBAL), au démarrage de la
    // session ou en sortie de veille : un signal, rien à interroger en boucle.
    std::thread::spawn(move || {
        let Ok(system) = Connection::system() else { return };
        let nm = "org.freedesktop.NetworkManager";
        let proxy = zbus::blocking::Proxy::new(&system, nm, "/org/freedesktop/NetworkManager", nm);
        let Ok(signals) = proxy.and_then(|p| p.receive_signal("StateChanged")) else { return };
        for msg in signals {
            if msg.body().deserialize::<u32>().is_ok_and(|state| state == 70) {
                let _ = online.queue(|b| b.network_online());
            }
        }
    });
    if let Err(e) = conn.object_server().at(PATH, vigie) {
        eprintln!("D-Bus {PATH} : {e}");
    }
    std::thread::spawn(move || {
        let proxy = zbus::blocking::Proxy::new(conn, FDO, FDO_PATH, FDO);
        let Ok(signals) = proxy.and_then(|p| p.receive_signal("ActionInvoked")) else { return };
        for msg in signals {
            if let Ok((id, _action)) = msg.body().deserialize::<(u32, String)>() {
                let _ = clicks.queue(move |b| b.notification_clicked(id as i32));
            }
        }
    });
}

pub fn set_unread(direct: u32, indirect: u32, services: Vec<(String, u32, u32)>, muted: bool) {
    let Some(conn) = CONN.get() else { return };
    let Ok(iface) = conn.object_server().interface::<_, Vigie>(PATH) else { return };
    let mut v = iface.get_mut();
    let changed = (v.direct != direct, v.indirect != indirect, v.services != services, v.muted != muted);
    (v.direct, v.indirect, v.services, v.muted) = (direct, indirect, services, muted);
    let emitter = iface.signal_emitter();
    let sent = zbus::block_on(async {
        if changed.0 {
            v.unread_direct_message_count_changed(emitter).await?;
        }
        if changed.1 {
            v.unread_indirect_message_count_changed(emitter).await?;
        }
        if changed.2 {
            v.unread_services_changed(emitter).await?;
        }
        if changed.3 {
            v.muted_changed(emitter).await?;
        }
        zbus::Result::Ok(())
    });
    if let Err(e) = sent {
        eprintln!("D-Bus PropertiesChanged : {e}");
    }
}

/// Envoie une notification au bureau ; renvoie son id (0 en cas d'échec).
pub fn notify(app_name: &str, title: &str, body: &str, icon: &str, sound: bool) -> u32 {
    let Some(conn) = CONN.get() else { return 0 };
    let mut hints: HashMap<&str, Value> = HashMap::new();
    hints.insert("desktop-entry", Value::from(NAME));
    if !icon.is_empty() {
        hints.insert("image-path", Value::from(icon));
    }
    if !sound {
        hints.insert("suppress-sound", Value::from(true));
    }
    let app_icon = if icon.is_empty() { NAME } else { icon };
    let actions = vec!["default", "Ouvrir"];
    let reply = conn.call_method(
        Some(FDO),
        FDO_PATH,
        Some(FDO),
        "Notify",
        &(app_name, 0u32, app_icon, title, body, actions, hints, -1i32),
    );
    match reply.and_then(|r| r.body().deserialize::<u32>()) {
        Ok(id) => id,
        Err(e) => {
            eprintln!("notification : {e}");
            0
        }
    }
}

// Trousseau du bureau (org.freedesktop.secrets : GNOME Keyring, KWallet) : mots de passe des certificats.
const SECRETS: &str = "org.freedesktop.secrets";
const SECRETS_PATH: &str = "/org/freedesktop/secrets";
/// Secret du protocole : session, paramètres, valeur, type.
type Secret = (OwnedObjectPath, Vec<u8>, Vec<u8>, String);

fn secrets(path: &str, iface: &str) -> zbus::Result<zbus::blocking::Proxy<'static>> {
    let conn = CONN.get().ok_or(zbus::Error::InterfaceNotFound)?;
    zbus::blocking::Proxy::new(conn, SECRETS, path.to_owned(), format!("org.freedesktop.Secret.{iface}"))
}

// ponytail: session « plain », le mot de passe passe en clair sur le bus privé de l'utilisateur ;
// « dh-ietf1024-sha256-aes128-cbc-pkcs7 » si ce bus devait être partagé.
fn secret_session() -> zbus::Result<OwnedObjectPath> {
    let (_, session): (OwnedValue, OwnedObjectPath) =
        secrets(SECRETS_PATH, "Service")?.call("OpenSession", &("plain", Value::from("")))?;
    Ok(session)
}

/// Le bureau demande d'ouvrir le trousseau (« / » : rien à demander). Faux si l'utilisateur refuse.
fn secret_prompt(prompt: &OwnedObjectPath) -> zbus::Result<bool> {
    if prompt.as_str() == "/" {
        return Ok(true);
    }
    let proxy = secrets(prompt.as_str(), "Prompt")?;
    let mut done = proxy.receive_signal("Completed")?;
    proxy.call::<_, _, ()>("Prompt", &"")?;
    let Some(msg) = done.next() else { return Ok(false) };
    let (dismissed, _): (bool, OwnedValue) = msg.body().deserialize()?;
    Ok(!dismissed)
}

fn secret_unlock(path: &OwnedObjectPath) -> zbus::Result<bool> {
    let (_, prompt): (Vec<OwnedObjectPath>, OwnedObjectPath) =
        secrets(SECRETS_PATH, "Service")?.call("Unlock", &(vec![path],))?;
    secret_prompt(&prompt)
}

fn secret_attributes(id: &str) -> HashMap<&str, &str> {
    HashMap::from([("application", NAME), ("certificate", id)])
}

fn secret_item(id: &str) -> zbus::Result<Option<OwnedObjectPath>> {
    let (unlocked, locked): (Vec<OwnedObjectPath>, Vec<OwnedObjectPath>) =
        secrets(SECRETS_PATH, "Service")?.call("SearchItems", &(secret_attributes(id),))?;
    if let Some(item) = unlocked.into_iter().next() {
        return Ok(Some(item));
    }
    match locked.into_iter().next() {
        Some(item) if secret_unlock(&item)? => Ok(Some(item)),
        _ => Ok(None),
    }
}

/// Mot de passe du certificat du service `id`, s'il est dans le trousseau.
pub fn read_secret(id: &str) -> zbus::Result<Option<String>> {
    let Some(item) = secret_item(id)? else { return Ok(None) };
    let (secret,): (Secret,) = secrets(item.as_str(), "Item")?.call("GetSecret", &(secret_session()?,))?;
    Ok(String::from_utf8(secret.2).ok())
}

/// Enregistre le mot de passe du certificat du service `id` ; vide, il est retiré.
pub fn save_secret(id: &str, password: &str) -> zbus::Result<()> {
    if password.is_empty() {
        if let Some(item) = secret_item(id)? {
            let prompt: OwnedObjectPath = secrets(item.as_str(), "Item")?.call("Delete", &())?;
            secret_prompt(&prompt)?;
        }
        return Ok(());
    }
    let collection: OwnedObjectPath = secrets(SECRETS_PATH, "Service")?.call("ReadAlias", &"default")?;
    if collection.as_str() == "/" || !secret_unlock(&collection)? {
        return Err(zbus::Error::Failure("trousseau absent ou fermé".into()));
    }
    let properties = HashMap::from([
        ("org.freedesktop.Secret.Item.Label", Value::from(format!("Vigie : certificat de {id}"))),
        ("org.freedesktop.Secret.Item.Attributes", Value::from(secret_attributes(id))),
    ]);
    let secret: Secret = (secret_session()?, Vec::new(), password.as_bytes().to_vec(), "text/plain".into());
    let (_, prompt): (OwnedObjectPath, OwnedObjectPath) =
        secrets(collection.as_str(), "Collection")?.call("CreateItem", &(properties, secret, true))?;
    secret_prompt(&prompt)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    /// Demande un trousseau ouvert sur le bus : `cargo test trousseau -- --ignored`, jamais sur le vrai.
    #[test]
    #[ignore]
    fn trousseau() {
        assert!(super::claim());
        assert_eq!(super::read_secret("essai").unwrap(), None);
        for password in ["un", "deux é"] {
            super::save_secret("essai", password).unwrap();
            assert_eq!(super::read_secret("essai").unwrap().as_deref(), Some(password));
        }
        assert_eq!(super::read_secret("autre").unwrap(), None);
        super::save_secret("essai", "").unwrap();
        assert_eq!(super::read_secret("essai").unwrap(), None);
    }
}
