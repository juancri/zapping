//! Tomar la sesión de Zapping de un navegador donde ya se inició sesión en
//! app.zapping.com: se leen sus cookies del perfil (como
//! `yt-dlp --cookies-from-browser`) y con ellas se pide /webplayer (ver
//! `Api::web_session`).
//!
//! - Firefox: `cookies.sqlite` en texto plano.
//! - Chrome, Chromium, Brave, Edge, Vivaldi: `Cookies`, cifradas con AES-128-CBC.
//!   La clave sale de la contraseña "… Safe Storage" del llavero (libsecret,
//!   vía `secret-tool`) para el prefijo `v11`, o de "peanuts" para `v10`.
//!
//! La sesión de la web queda ligada al User-Agent del navegador donde se
//! inició, así que también se arma el de cada navegador, con la versión que
//! anota en su perfil.
//!
//! Las bases se copian a un directorio temporal antes de abrirlas: el
//! navegador abierto las tiene bloqueadas y los cambios recientes están en el
//! `-wal`.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::api::Cookie;

/// Cookies de zapping.com de un perfil.
pub struct Found {
    /// "Firefox (default-release)", "Chrome (Default)"…
    pub source: String,
    pub cookies: Vec<Cookie>,
    /// El User-Agent de ese navegador.
    pub user_agent: String,
}

/// Versión mayor de un texto como "159.0_20261027034604/…" o "156.0.8078.79".
fn major(version: &str) -> Option<u32> {
    version.trim().split(['.', '_']).next()?.parse().ok()
}

/// User-Agent de Firefox en Linux para la versión de su perfil
/// (compatibility.ini: `LastVersion=159.0_…`).
fn firefox_user_agent(profile: &Path) -> String {
    let v = std::fs::read_to_string(profile.join("compatibility.ini"))
        .ok()
        .and_then(|s| s.lines().find_map(|l| l.strip_prefix("LastVersion=").and_then(major)))
        .unwrap_or(140);
    format!("Mozilla/5.0 (X11; Linux x86_64; rv:{v}.0) Gecko/20100101 Firefox/{v}.0")
}

/// User-Agent de un navegador Chromium en Linux (`Last Version` en su
/// directorio). Chrome solo muestra la versión mayor.
fn chromium_user_agent(browser: &Chromium) -> String {
    let v = std::fs::read_to_string(config().join(browser.dir).join("Last Version")).ok().and_then(|s| major(&s)).unwrap_or(140);
    let edge = if browser.name == "Edge" { format!(" Edg/{v}.0.0.0") } else { String::new() };
    format!("Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{v}.0.0.0 Safari/537.36{edge}")
}

/// zapping.com y sus subdominios (app, caucau…).
fn applies(host: &str) -> bool {
    let host = host.trim_start_matches('.');
    host == "zapping.com" || host.ends_with(".zapping.com")
}

fn home() -> PathBuf {
    gtk::glib::home_dir()
}

fn config() -> PathBuf {
    gtk::glib::user_config_dir()
}

fn modified(path: &Path) -> SystemTime {
    std::fs::metadata(path).and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH)
}

/// Copia la base (y su -wal/-journal) a un directorio temporal y la abre.
fn open_copy(db: &Path) -> Result<(rusqlite::Connection, TempDir), String> {
    let dir = TempDir::new()?;
    let name = db.file_name().ok_or("Ruta inválida")?.to_string_lossy().to_string();
    std::fs::copy(db, dir.0.join(&name)).map_err(|e| format!("No se pudo leer {}: {e}", db.display()))?;
    for suffix in ["-wal", "-shm", "-journal"] {
        let side = db.with_file_name(format!("{name}{suffix}"));
        if side.exists() {
            let _ = std::fs::copy(&side, dir.0.join(format!("{name}{suffix}")));
        }
    }
    let conn = rusqlite::Connection::open(dir.0.join(&name)).map_err(|e| e.to_string())?;
    Ok((conn, dir))
}

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Result<Self, String> {
        let nanos = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("zapping-cookies-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        }
        Ok(Self(dir))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn nonempty(cookies: Vec<Cookie>) -> Option<Vec<Cookie>> {
    (!cookies.is_empty()).then_some(cookies)
}

// --- Firefox -------------------------------------------------------------------

fn firefox_profiles() -> Vec<(String, PathBuf)> {
    let roots = [
        home().join(".mozilla/firefox"),
        config().join("mozilla/firefox"),
        home().join(".var/app/org.mozilla.firefox/.mozilla/firefox"),
        home().join("snap/firefox/common/.mozilla/firefox"),
        home().join(".librewolf"),
    ];
    let mut out = Vec::new();
    for root in roots {
        let Ok(entries) = std::fs::read_dir(&root) else { continue };
        for entry in entries.flatten() {
            let db = entry.path().join("cookies.sqlite");
            if db.is_file() {
                let name = entry.file_name().to_string_lossy().to_string();
                // "abcd1234.default-release" → "default-release"
                let name = name.split_once('.').map(|(_, n)| n.to_string()).unwrap_or(name);
                let browser = if root.ends_with(".librewolf") { "LibreWolf" } else { "Firefox" };
                out.push((format!("{browser} ({name})"), db));
            }
        }
    }
    out
}

fn firefox_cookies(db: &Path) -> Result<Option<Vec<Cookie>>, String> {
    let (conn, _dir) = open_copy(db)?;
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let mut stmt = conn.prepare("SELECT host, name, value, expiry FROM moz_cookies").map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?)))
        .map_err(|e| e.to_string())?;
    let mut cookies = Vec::new();
    for (host, name, value, expiry) in rows.flatten() {
        // Firefox guarda expiry en segundos (versiones nuevas, en ms).
        let expiry = if expiry > 100_000_000_000 { expiry / 1000 } else { expiry };
        if applies(&host) && expiry > now {
            cookies.push(Cookie { domain: host, name, value });
        }
    }
    Ok(nonempty(cookies))
}

// --- Chromium --------------------------------------------------------------------

struct Chromium {
    name: &'static str,
    dir: &'static str,
    /// `application` del secreto en el llavero.
    keyring: &'static str,
}

const CHROMIUMS: [Chromium; 5] = [
    Chromium { name: "Chrome", dir: "google-chrome", keyring: "chrome" },
    Chromium { name: "Chromium", dir: "chromium", keyring: "chromium" },
    Chromium { name: "Brave", dir: "BraveSoftware/Brave-Browser", keyring: "brave" },
    Chromium { name: "Edge", dir: "microsoft-edge", keyring: "chromium" },
    Chromium { name: "Vivaldi", dir: "vivaldi", keyring: "chrome" },
];

fn chromium_profiles(browser: &Chromium) -> Vec<(String, PathBuf)> {
    let root = config().join(browser.dir);
    let Ok(entries) = std::fs::read_dir(&root) else { return Vec::new() };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name != "Default" && !name.starts_with("Profile ") {
            continue;
        }
        for db in [entry.path().join("Network/Cookies"), entry.path().join("Cookies")] {
            if db.is_file() {
                out.push((format!("{} ({name})", browser.name), db));
                break;
            }
        }
    }
    out
}

/// Contraseña de "… Safe Storage" en el llavero, si hay.
fn keyring_password(application: &str) -> Option<Vec<u8>> {
    let out = std::process::Command::new("secret-tool").args(["lookup", "application", application]).output().ok()?;
    let pw = String::from_utf8(out.stdout).ok()?;
    let pw = pw.trim_end_matches('\n');
    (out.status.success() && !pw.is_empty()).then(|| pw.as_bytes().to_vec())
}

fn derive_key(password: &[u8]) -> [u8; 16] {
    let mut key = [0u8; 16];
    pbkdf2::pbkdf2_hmac::<sha1::Sha1>(password, b"saltysalt", 1, &mut key);
    key
}

fn decrypt(data: &[u8], key: &[u8; 16]) -> Option<Vec<u8>> {
    use aes::cipher::{block_padding::Pkcs7, BlockDecryptMut, KeyIvInit};
    let iv = [b' '; 16];
    cbc::Decryptor::<aes::Aes128>::new(key.into(), &iv.into()).decrypt_padded_vec_mut::<Pkcs7>(data).ok()
}

fn chromium_cookies(db: &Path, keyring: &str) -> Result<Option<Vec<Cookie>>, String> {
    let (conn, _dir) = open_copy(db)?;
    // Desde la versión 24 el valor descifrado lleva antes el SHA-256 del dominio.
    let version: i64 = conn
        .query_row("SELECT value FROM meta WHERE key = 'version'", [], |r| r.get::<_, String>(0))
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    // expires_utc: microsegundos desde 1601; 0 = cookie de sesión.
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_micros() as i64).unwrap_or(0) + 11_644_473_600_000_000;
    let mut stmt = conn
        .prepare("SELECT host_key, name, value, encrypted_value, expires_utc FROM cookies")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, Vec<u8>>(3)?, r.get::<_, i64>(4)?))
        })
        .map_err(|e| e.to_string())?;
    let v10 = derive_key(b"peanuts");
    let mut v11: Option<Option<[u8; 16]>> = None;
    let mut cookies = Vec::new();
    let mut undecryptable = false;
    for (host, name, value, encrypted, expires) in rows.flatten() {
        if !applies(&host) || (expires != 0 && expires < now) {
            continue;
        }
        if !value.is_empty() || encrypted.is_empty() {
            cookies.push(Cookie { domain: host, name, value });
            continue;
        }
        let key = match &encrypted[..3.min(encrypted.len())] {
            b"v10" => Some(v10),
            b"v11" => *v11.get_or_insert_with(|| keyring_password(keyring).map(|p| derive_key(&p))),
            _ => None,
        };
        let plain = key.and_then(|k| decrypt(&encrypted[3..], &k));
        match plain {
            Some(mut plain) => {
                if version >= 24 && plain.len() >= 32 {
                    plain.drain(..32);
                }
                cookies.push(Cookie { domain: host, name, value: String::from_utf8_lossy(&plain).into_owned() });
            }
            None => undecryptable = true,
        }
    }
    if cookies.is_empty() && undecryptable {
        return Err("no se pudieron descifrar sus cookies (¿el llavero está bloqueado o no está secret-tool?)".into());
    }
    Ok(nonempty(cookies))
}

/// Cookies de zapping.com de todos los perfiles que tienen alguna,
/// empezando por el perfil usado más recientemente. También devuelve los
/// errores de los perfiles que no se pudieron leer.
pub fn find() -> (Vec<Found>, Vec<String>) {
    let mut candidates: Vec<(String, PathBuf, Option<&'static str>, String)> = Vec::new();
    for (source, db) in firefox_profiles() {
        let ua = firefox_user_agent(db.parent().unwrap_or(&db));
        candidates.push((source, db, None, ua));
    }
    for browser in &CHROMIUMS {
        for (source, db) in chromium_profiles(browser) {
            candidates.push((source, db, Some(browser.keyring), chromium_user_agent(browser)));
        }
    }
    candidates.sort_by_key(|(_, db, _, _)| std::cmp::Reverse(modified(db)));

    let mut found = Vec::new();
    let mut errors = Vec::new();
    for (source, db, keyring, user_agent) in candidates {
        let result = match keyring {
            None => firefox_cookies(&db),
            Some(k) => chromium_cookies(&db, k),
        };
        match result {
            Ok(Some(cookies)) => found.push(Found { source, cookies, user_agent }),
            Ok(None) => {}
            Err(e) => errors.push(format!("{source}: {e}")),
        }
    }
    (found, errors)
}
