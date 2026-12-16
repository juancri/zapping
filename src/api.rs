//! Cliente de la API de Zapping. Hay dos variantes de la misma API, según
//! cómo se inició sesión (ver `Device`):
//! - la de la app de Android TV (com.zappingtv.tv 2.6.3-ALT), si el equipo se
//!   vinculó con un código;
//! - la del webplayer (app.zapping.com/webplayer), si se inició sesión con
//!   correo y clave o se tomó la sesión de un navegador. El loginToken (un JWT)
//!   viene escrito en el HTML de /webplayer, que lo arma con la cookie de sesión.
//!
//! Todas las llamadas son bloqueantes: se hacen desde un hilo con
//! `gio::spawn_blocking` (ver `app::blocking`).
//!
//! Hosts (Zapping.java en el APK):
//! - benja ("meteoro"): vincular el equipo con un código y loginWithToken.
//! - drhouse: sesión de reproducción (playToken) y heartbeat.
//! - alquinta: lista de canales con sus URLs, playcanal, init y PIN parental.
//! - charly: programación (EPG).
//! - davinci: imágenes (logos y fotos de programas).
//!
//! Las respuestas son `{ status, data }`; los cuerpos van como formulario.

use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const METEORO: &str = "https://benja.zappingtv.com";
const DRHOUSE: &str = "https://drhouse.zappingtv.com/";
const CHANNELS: &str = "https://alquinta.zappingtv.com/";
const EPG: &str = "https://charly.zappingtv.com/v2/";
pub const IMAGES: &str = "https://davinci.zappingtv.com/";
/// Página donde se ingresa el código de vinculación (también va en el QR).
pub const LINK_URL: &str = "https://www.zapping.com/smart/";
/// Página del webplayer: con la cookie de sesión trae el loginToken y el uuid
/// en campos ocultos; sin sesión redirige al login.
pub const WEBPLAYER_URL: &str = "https://app.zapping.com/webplayer";
/// Renueva la sesión del webplayer a partir de la de caucau (el botón "Ver
/// TV" del dashboard).
const WATCH_URL: &str = "https://caucau.zapping.com/watch";
/// Login de la web (correo y clave, Google, Apple), con reCAPTCHA.
pub const WEB_LOGIN_URL: &str = "https://app.zapping.com/v2/login/";

/// Mismo formato que el user agent de la app (el de ExoPlayer sin el nombre
/// de la app, más fabricante, modelo y versión de Android), con los datos de
/// este cliente.
pub const USER_AGENT: &str =
    "(Linux;Android 12) AndroidXMedia3/1.8.0 Manufacturer: Linux Model: Desktop Device: zapping-linux SDK_INT: 31";
const DEVICE_INFO: &str =
    r#"{"Manufacturer":"Linux","Model":"Desktop","Device":"zapping-linux","SDK_INT":"31"}"#;

pub type R<T> = Result<T, String>;

/// Con qué variante de la API se habla. Cada loginToken se usa con la variante
/// con que se obtuvo, así que se guarda junto con la sesión.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Device {
    /// La app de Android TV: vinculación con código.
    #[default]
    AndroidTv,
    /// El webplayer: sesión de la web.
    Web,
}

impl Device {
    /// El `{device}` de las rutas.
    fn path(self) -> &'static str {
        match self {
            Device::AndroidTv => "androidtv",
            Device::Web => "webplayer",
        }
    }

    /// playcanal y el PIN parental: la web usa las rutas de smarttv.
    fn alquinta(self) -> &'static str {
        match self {
            Device::AndroidTv => "androidtv",
            Device::Web => "smarttv",
        }
    }
}

/// Una cookie de un navegador. `domain` como lo guardan los navegadores:
/// ".zapping.com" (vale para los subdominios) o "caucau.zapping.com".
#[derive(Clone, Debug, PartialEq)]
pub struct Cookie {
    pub domain: String,
    pub name: String,
    pub value: String,
}

impl Cookie {
    /// Si el navegador la mandaría a `host`.
    pub fn applies_to(&self, host: &str) -> bool {
        let d = self.domain.trim_start_matches('.');
        host == d || host.ends_with(&format!(".{d}"))
    }

    /// Una cabecera Set-Cookie de una respuesta de `host`.
    fn parse_set_cookie(header: &str, host: &str) -> Option<Self> {
        let mut parts = header.split(';');
        let (name, value) = parts.next()?.trim().split_once('=')?;
        let mut domain = host.to_string();
        for attr in parts {
            if let Some((k, v)) = attr.trim().split_once('=') {
                if k.eq_ignore_ascii_case("domain") && !v.trim().is_empty() {
                    domain = format!(".{}", v.trim().trim_start_matches('.'));
                }
            }
        }
        Some(Self { domain, name: name.trim().to_string(), value: value.trim().to_string() })
    }
}

/// La cabecera Cookie que un navegador mandaría a `host`.
pub fn cookie_header(jar: &[Cookie], host: &str) -> String {
    jar.iter().filter(|c| c.applies_to(host)).map(|c| format!("{}={}", c.name, c.value)).collect::<Vec<_>>().join("; ")
}

/// Sesión tomada de la web (/webplayer).
pub struct WebSession {
    pub login_token: String,
    pub uuid: Option<String>,
    /// El User-Agent del navegador donde se inició sesión: la sesión de la web
    /// queda ligada a él, y loginWithToken rechaza el token con cualquier otro.
    pub user_agent: String,
}

#[derive(Clone, Default)]
struct Tokens {
    login: Option<String>,
    play: Option<String>,
    device: Device,
    /// uuid del equipo; la web lo manda también en el heartbeat.
    uuid: Option<String>,
    /// User-Agent de la sesión web (ver `WebSession::user_agent`).
    user_agent: Option<String>,
}

#[derive(Clone)]
pub struct Api {
    agent: ureq::Agent,
    tokens: Arc<Mutex<Tokens>>,
}

#[derive(Clone, Debug)]
pub struct User {
    pub first_name: String,
}

pub enum Linked {
    /// Aún no se ingresa el código: volver a preguntar en estos segundos.
    Waiting(u64),
    Token(String),
}

pub struct Heartbeat {
    pub ok: bool,
    /// Segundos hasta el próximo heartbeat (nextHB).
    pub next: Option<u64>,
    /// Pedidos del servidor al equipo: cerrar sesión, cambiar de canal…
    pub requests: Vec<Value>,
}

#[derive(Default)]
pub struct Init {
    pub default_channel: Option<i64>,
    /// Canales que no se le muestran a este usuario.
    pub filtered: Vec<i64>,
}

#[derive(Clone, Debug)]
pub struct Channel {
    pub id: i64,
    pub name: String,
    pub number: i64,
    /// Identificador de texto del canal (`image` en la API): con él se piden la
    /// programación y el logo.
    pub alias: String,
    pub url: String,
    pub url_sub: String,
    /// "a" si la URL necesita el playToken (`?token=`).
    pub token: String,
    pub has_sub: bool,
    pub has_hd: bool,
    /// Horas hacia atrás que se pueden ver de programas ya emitidos.
    pub reverse_epg: i64,
    pub start_over: bool,
    pub parental: bool,
}

impl Channel {
    fn from_json(v: &Value) -> Option<Self> {
        Some(Self {
            id: int(v.get("id")?)?,
            name: text(v, "name")?,
            number: int(v.get("number")?)?,
            alias: text(v, "image")?,
            url: text(v, "url").unwrap_or_default(),
            url_sub: text(v, "url_sub").unwrap_or_default(),
            token: text(v, "token").unwrap_or_default(),
            has_sub: flag(v, "has_sub"),
            has_hd: flag(v, "has_hd"),
            reverse_epg: v.get("reverse_epg").and_then(int).unwrap_or(0),
            start_over: flag(v, "start_over"),
            parental: v.get("parental").and_then(int).unwrap_or(0) == 1,
        })
    }

    /// Logo blanco (para fondo oscuro), como en el banner de la app.
    pub fn logo_url(&self) -> String {
        format!("{IMAGES}gato/media/200/canales/white/{}.png", self.alias)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Show {
    /// Segundos Unix.
    pub start: i64,
    pub end: i64,
    pub title: String,
    pub image: Option<String>,
    pub episode_title: Option<String>,
    pub season: Option<String>,
    pub episode: Option<String>,
    pub kind: Option<String>,
}

impl Show {
    fn from_json(v: &Value) -> Option<Self> {
        let episode = v.get("episode_info").filter(|e| e.is_object());
        let ep = |k: &str| episode.and_then(|e| e.get(k)).and_then(as_string);
        Some(Self {
            start: int(v.get("start_time")?)?,
            end: int(v.get("end_time")?)?,
            title: text(v, "title")?,
            image: text(v, "image_wide"),
            episode_title: ep("title").filter(|t| !t.is_empty()),
            season: ep("season"),
            episode: ep("number"),
            kind: text(v, "sub_type").or_else(|| text(v, "zapping_type")),
        })
    }

    /// "T14 · E11 · Panguipulli", o None si no es un episodio.
    pub fn episode_line(&self) -> Option<String> {
        let mut parts = Vec::new();
        if let Some(s) = &self.season {
            parts.push(format!("T{s}"));
        }
        if let Some(e) = &self.episode {
            parts.push(format!("E{e}"));
        }
        if let Some(t) = &self.episode_title {
            if !t.eq_ignore_ascii_case(&self.title) {
                parts.push(sentence_case(t));
            }
        }
        (!parts.is_empty()).then(|| parts.join(" · "))
    }

    pub fn image_url(&self, width: u32) -> Option<String> {
        self.image.as_ref().map(|i| format!("{IMAGES}epg/{i}?w={width}"))
    }
}

#[derive(Clone, Debug, Default)]
pub struct ShowInfo {
    pub description: String,
    pub genres: String,
    pub rating: Option<String>,
    pub year: Option<i64>,
}

/// La programación de varios canales trae algunos títulos de episodio en
/// mayúsculas ("PANGUIPULLI"): se dejan en tipo oración.
fn sentence_case(s: &str) -> String {
    if s.chars().any(|c| c.is_lowercase()) {
        return s.to_string();
    }
    let lower = s.to_lowercase();
    let mut chars = lower.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

fn int(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| v.as_str()?.trim().parse().ok())
}

fn as_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn text(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(as_string)
}

fn flag(v: &Value, key: &str) -> bool {
    match v.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0) != 0,
        Some(Value::String(s)) => s == "1" || s == "true",
        _ => false,
    }
}

fn status(v: &Value) -> bool {
    v.get("status").is_some_and(|s| s.as_bool() == Some(true))
}

fn shows(v: Option<&Value>) -> Vec<Show> {
    v.and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Show::from_json).collect())
        .unwrap_or_default()
}

impl Api {
    pub fn new() -> Self {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(15)))
            .http_status_as_error(false)
            .build()
            .into();
        Self { agent, tokens: Arc::default() }
    }

    pub fn agent(&self) -> ureq::Agent {
        self.agent.clone()
    }

    pub fn set_login_token(&self, token: Option<String>) {
        self.tokens.lock().unwrap().login = token;
    }

    /// `user_agent`: el de la sesión web, que se usa en todas las llamadas.
    pub fn set_device(&self, device: Device, uuid: Option<String>, user_agent: Option<String>) {
        let mut t = self.tokens.lock().unwrap();
        t.device = device;
        t.uuid = uuid;
        t.user_agent = user_agent.filter(|u| device == Device::Web && !u.is_empty());
    }

    fn device(&self) -> Device {
        self.tokens.lock().unwrap().device
    }

    pub fn set_play_token(&self, token: Option<String>) {
        self.tokens.lock().unwrap().play = token;
    }

    pub fn play_token(&self) -> Option<String> {
        self.tokens.lock().unwrap().play.clone()
    }

    fn login_token(&self) -> R<String> {
        self.tokens.lock().unwrap().login.clone().ok_or_else(|| "Sin sesión".to_string())
    }

    /// Cabeceras de todas las llamadas, como Fetcher.java: user agent, idioma
    /// y los tokens de sesión si los hay.
    fn headers<B>(&self, mut req: ureq::RequestBuilder<B>) -> ureq::RequestBuilder<B> {
        let tokens = self.tokens.lock().unwrap().clone();
        let ua = tokens.user_agent.as_deref().unwrap_or(USER_AGENT);
        req = req.header("User-Agent", ua).header("Accept-Language", "es");
        if let Some(t) = tokens.play.filter(|t| !t.is_empty()) {
            req = req.header("zPlayToken", t);
        }
        if let Some(t) = tokens.login.filter(|t| !t.is_empty()) {
            req = req.header("zLoginToken", t);
        }
        req
    }

    fn post(&self, url: &str, form: &[(&str, &str)]) -> R<Value> {
        let req = self.headers(self.agent.post(url));
        let res = req.send_form(form.iter().copied());
        read_json(res)
    }

    // --- Vincular el equipo ---------------------------------------------

    /// Código de 5 dígitos para vincular el equipo, y el uuid del equipo (se
    /// reusa en los pedidos siguientes).
    pub fn get_code(&self, uuid: Option<&str>) -> R<(String, String)> {
        let mut form = vec![("acquisition", "Android TV")];
        if let Some(u) = uuid {
            form.push(("uuid", u));
        }
        let v = self.post(&format!("{METEORO}/activation/V20/androidtv/getcode"), &form)?;
        let data = v.get("data").ok_or("Respuesta sin código")?;
        let code = data.get("code").and_then(as_string).ok_or("Respuesta sin código")?;
        let uuid = text(data, "uuid").ok_or("Respuesta sin uuid")?;
        Ok((format!("{code:0>5}"), uuid))
    }

    pub fn check_linked(&self, code: &str) -> R<Linked> {
        let v = self.post(&format!("{METEORO}/activation/V20/androidtv/linked"), &[("code", code)])?;
        let data = v.get("data").ok_or("Respuesta inválida")?;
        if data.get("logged").and_then(Value::as_bool) == Some(true) {
            if let Some(token) = text(data, "data").filter(|t| !t.is_empty()) {
                return Ok(Linked::Token(token));
            }
        }
        let next = data.get("nextQuery").and_then(int).unwrap_or(3).clamp(1, 30) as u64;
        Ok(Linked::Waiting(next))
    }

    // --- Sesión de la web -------------------------------------------------

    /// Saca el loginToken y el uuid de la web a partir de las cookies de un
    /// navegador (o del WebView). Como el botón "Ver TV" del dashboard: primero
    /// `caucau.zapping.com/watch` con la sesión nueva (la de caucau, que dura),
    /// que renueva la sesión del webplayer en app.zapping.com (que expira); y
    /// después /webplayer, que trae el token en sus campos ocultos.
    ///
    /// `user_agent` tiene que ser el del navegador de esas cookies: la sesión
    /// de caucau está ligada a él.
    pub fn web_session(&self, cookies: &[Cookie], user_agent: &str) -> R<WebSession> {
        let mut jar = cookies.to_vec();
        let res = self
            .agent
            .get(WATCH_URL)
            .header("User-Agent", user_agent)
            .header("Accept", "application/json, application/problem+json")
            .header("Accept-Language", "es")
            .header("X-Tenant-Slug", "zapping-cl")
            .header("Origin", "https://app.zapping.com")
            .header("Referer", "https://app.zapping.com/v2/dashboard/")
            .header("Cookie", cookie_header(&jar, "caucau.zapping.com"))
            .call();
        match res {
            Ok(res) => {
                let code = res.status().as_u16();
                for v in res.headers().get_all("set-cookie") {
                    if let Some(c) = v.to_str().ok().and_then(|v| Cookie::parse_set_cookie(v, "caucau.zapping.com")) {
                        jar.retain(|o| !(o.name == c.name && o.domain.trim_start_matches('.') == c.domain.trim_start_matches('.')));
                        jar.push(c);
                    }
                }
                if code == 401 || code == 403 {
                    return Err("La sesión no es válida o ya expiró".into());
                }
            }
            Err(e) => return Err(format!("Sin conexión: {e}")),
        }

        let res = self
            .agent
            .get(WEBPLAYER_URL)
            .config()
            .max_redirects(0)
            .build()
            .header("User-Agent", user_agent)
            .header("Accept", "text/html")
            .header("Accept-Language", "es")
            .header("Referer", "https://app.zapping.com/v2/dashboard/")
            .header("Cookie", cookie_header(&jar, "app.zapping.com"))
            .call();
        let mut res = res.map_err(|e| format!("Sin conexión: {e}"))?;
        let code = res.status().as_u16();
        if (300..400).contains(&code) {
            let to = res.headers().get("location").and_then(|v| v.to_str().ok()).unwrap_or("?").to_string();
            return Err(format!("La sesión no es válida o ya expiró (redirige a {to})"));
        }
        if code != 200 {
            return Err(format!("El webplayer respondió HTTP {code}"));
        }
        let html = res.body_mut().read_to_string().map_err(|e| format!("Respuesta incompleta: {e}"))?;
        let login_token = hidden_input(&html, "loginToken")
            .filter(|t| !t.is_empty())
            .ok_or("La página del webplayer no trae la sesión")?;
        let uuid = hidden_input(&html, "uuid").filter(|u| !u.is_empty());
        Ok(WebSession { login_token, uuid, user_agent: user_agent.to_string() })
    }

    // --- Sesión ---------------------------------------------------------

    /// Ok(None) si el token ya no vale (hay que volver a vincular).
    pub fn login_with_token(&self, token: &str) -> R<Option<User>> {
        let (device, uuid) = {
            let t = self.tokens.lock().unwrap();
            (t.device, t.uuid.clone())
        };
        let mut form = vec![("token", token)];
        if let (Device::Web, Some(u)) = (device, uuid.as_deref()) {
            form.push(("uuid", u));
        }
        let v = self.post(&format!("{METEORO}/users/v40/{}/loginWithToken", device.path()), &form)?;
        if !status(&v) {
            return Ok(None);
        }
        let data = v.get("data").ok_or("Respuesta sin usuario")?;
        Ok(Some(User { first_name: text(data, "firstName").unwrap_or_default() }))
    }

    /// Abre la sesión de reproducción en drhouse: devuelve el playToken, que
    /// va en las URLs de los streams y en el heartbeat.
    pub fn login_house(&self, token: &str, uuid: Option<&str>) -> R<String> {
        let mut form = vec![("token", token)];
        if let Some(u) = uuid {
            form.push(("uuid", u));
        }
        let v = self.post(&format!("{DRHOUSE}login/V20/{}", self.device().path()), &form)?;
        if !status(&v) {
            return Err("No se pudo iniciar la sesión de reproducción".into());
        }
        v.get("data").and_then(|d| text(d, "playToken")).ok_or_else(|| "Respuesta sin playToken".into())
    }

    pub fn heartbeat(&self, play_token: &str) -> R<Heartbeat> {
        let (device, uuid) = {
            let t = self.tokens.lock().unwrap();
            (t.device, t.uuid.clone())
        };
        let mut form = vec![("playtoken", play_token), ("deviceInfo", DEVICE_INFO)];
        if let (Device::Web, Some(u)) = (device, uuid.as_deref()) {
            form.push(("uuid", u));
        }
        let v = self.post(&format!("{DRHOUSE}hb/v1/{}", device.path()), &form)?;
        let data = v.get("data");
        let requests = data
            .filter(|d| flag(d, "has_requests"))
            .and_then(|d| d.get("requests"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        Ok(Heartbeat {
            ok: status(&v),
            next: data.and_then(|d| d.get("nextHB")).and_then(int).map(|n| n.clamp(5, 600) as u64),
            requests,
        })
    }

    // --- Canales --------------------------------------------------------

    pub fn init(&self) -> R<Init> {
        let token = self.login_token()?;
        if self.device() == Device::Web {
            // La web no tiene init: los canales ocultos vienen de
            // channelsfilteredforuser (y el canal por omisión, de su HTML).
            let v = self.post(&format!("{CHANNELS}v30/smarttv/channelsfilteredforuser"), &[("token", &token)])?;
            let filtered = v.get("data").and_then(Value::as_array).map(|a| a.iter().filter_map(int).collect()).unwrap_or_default();
            return Ok(Init { default_channel: None, filtered });
        }
        let v = self.post(&format!("{CHANNELS}v31/androidtv/init"), &[("token", &token)])?;
        if !status(&v) {
            return Ok(Init::default());
        }
        let data = v.get("data").cloned().unwrap_or_default();
        Ok(Init {
            default_channel: data.get("default_channel").and_then(int).filter(|&n| n != 0),
            filtered: data
                .get("filtered_medias")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(int).collect())
                .unwrap_or_default(),
        })
    }

    /// Canales del usuario, ordenados por número, con la URL de su stream en
    /// la calidad pedida ("auto", "high" o "low").
    pub fn channels(&self, quality: &str, hevc: bool, low_latency: bool) -> R<Vec<Channel>> {
        let token = self.login_token()?;
        let b = |on: bool| if on { "1" } else { "0" };
        let form = [
            ("quality", quality),
            ("hevc", b(hevc)),
            ("is3g", "0"),
            ("lowLatency", b(low_latency)),
            ("token", &token),
        ];
        let v = self.post(&format!("{CHANNELS}v31/{}/channelswithurl", self.device().path()), &form)?;
        let data = v.get("data").and_then(Value::as_object).ok_or("No se pudo obtener la lista de canales")?;
        let mut list: Vec<Channel> = data.values().filter_map(Channel::from_json).collect();
        list.sort_by_key(|c| (c.number, c.id));
        Ok(list)
    }

    /// Avisa que se empezó a ver un canal. Devuelve si está bloqueado (no
    /// incluido en el plan), si el servidor lo dice.
    pub fn play_canal(&self, id: i64, subtitles: bool, quality: &str) -> R<Option<bool>> {
        let token = self.login_token()?;
        let id = id.to_string();
        let form = [
            ("media", id.as_str()),
            ("token", &token),
            ("sub", if subtitles { "1" } else { "0" }),
            ("qlty", quality),
            ("is3g", "0"),
            ("hevc", "0"),
        ];
        let v = self.post(&format!("{CHANNELS}v30/{}/playcanal", self.device().alquinta()), &form)?;
        Ok(v.get("data").and_then(|d| d.get("locked")).and_then(Value::as_bool))
    }

    pub fn check_pin(&self, pin: &str) -> R<bool> {
        let token = self.login_token()?;
        let v = self.post(&format!("{CHANNELS}V30/{}/checkParentalCode", self.device().alquinta()), &[("pin", pin), ("token", &token)])?;
        Ok(status(&v) && v.get("data").is_some_and(|d| flag(d, "unlock")))
    }

    // --- Programación ---------------------------------------------------

    /// Programación cercana de todos los canales (dos pasados, el actual y dos
    /// siguientes), por alias, y en cuántos ms conviene volver a pedirla.
    pub fn now_playing(&self) -> R<(HashMap<String, Vec<Show>>, u64)> {
        let v = self.post(&format!("{EPG}{}/nowplaying", self.device().path()), &[])?;
        let data = v.get("data").and_then(Value::as_object).ok_or("No se pudo obtener la programación")?;
        let mut epg = HashMap::new();
        for (alias, c) in data {
            let mut list = shows(c.get("past"));
            list.extend(c.get("now").and_then(Show::from_json));
            list.extend(shows(c.get("next")));
            epg.insert(alias.clone(), list);
        }
        let next = v.get("next_update").and_then(int).unwrap_or(60_000).clamp(30_000, 180_000) as u64;
        Ok((epg, next))
    }

    /// Programas que empiezan después de `from` (de a dos).
    pub fn next_shows(&self, alias: &str, from: i64) -> R<Vec<Show>> {
        let v = self.post(&format!("{EPG}{}/{alias}/next", self.device().path()), &[("from", &from.to_string())])?;
        Ok(shows(v.get("data")))
    }

    /// Programas anteriores a `from`.
    pub fn past_shows(&self, alias: &str, from: i64) -> R<Vec<Show>> {
        let v = self.post(&format!("{EPG}{}/{alias}/past", self.device().path()), &[("from", &from.to_string())])?;
        Ok(shows(v.get("data")))
    }

    pub fn show_info(&self, alias: &str, start: i64) -> R<ShowInfo> {
        let v = self.post(&format!("{EPG}{}/{alias}/info/{start}", self.device().path()), &[])?;
        let d = v.get("data").ok_or("Sin información")?;
        let description = ["desc_250", "desc_100", "desc_60"]
            .iter()
            .find_map(|k| text(d, k).filter(|s| !s.trim().is_empty()))
            .unwrap_or_default();
        let genres = d
            .get("genres")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(as_string).take(2).collect::<Vec<_>>().join(", "))
            .unwrap_or_default();
        Ok(ShowInfo {
            description,
            genres,
            rating: text(d, "rating_age").filter(|r| !r.is_empty() && r != "null"),
            year: d.get("release_date").and_then(int).filter(|&y| y > 1900),
        })
    }
}

/// Valor del `<input id="…">` de una página (los campos ocultos del webplayer).
fn hidden_input(html: &str, id: &str) -> Option<String> {
    let needle = format!("id=\"{id}\"");
    let at = html.find(&needle)?;
    let start = html[..at].rfind('<')?;
    let end = at + html[at..].find('>')?;
    let tag = &html[start..end];
    let v = tag.find("value=\"")? + 7;
    let value = &tag[v..v + tag[v..].find('"')?];
    Some(value.replace("&amp;", "&").replace("&quot;", "\"").replace("&#x3D;", "=").replace("&#61;", "="))
}

/// Cuerpo JSON de una respuesta. Como asyncGet en Fetcher.java, un arreglo
/// suelto se entrega como `{ data: [...] }`.
fn read_json(res: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> R<Value> {
    let mut res = res.map_err(|e| format!("Sin conexión: {e}"))?;
    let code = res.status().as_u16();
    let body = res
        .body_mut()
        .with_config()
        .limit(64 * 1024 * 1024)
        .read_to_string()
        .map_err(|e| format!("Respuesta incompleta: {e}"))?;
    let body = body.trim();
    if body.starts_with('[') {
        return Ok(serde_json::json!({ "data": serde_json::from_str::<Value>(body).map_err(|e| e.to_string())? }));
    }
    serde_json::from_str(body).map_err(|_| format!("Respuesta inválida (HTTP {code})"))
}

#[cfg(test)]
mod tests {
    use super::hidden_input;

    #[test]
    fn cookies_por_dominio() {
        use super::{cookie_header, Cookie};
        let c = |d: &str, n: &str| Cookie { domain: d.into(), name: n.into(), value: "v".into() };
        let jar = [c(".zapping.com", "a"), c("caucau.zapping.com", "b"), c("app.zapping.com", "c"), c(".otro.com", "d")];
        assert_eq!(cookie_header(&jar, "caucau.zapping.com"), "a=v; b=v");
        assert_eq!(cookie_header(&jar, "app.zapping.com"), "a=v; c=v");
        let s = Cookie::parse_set_cookie("sid=xyz; Path=/; Domain=zapping.com; HttpOnly", "caucau.zapping.com").unwrap();
        assert_eq!((s.domain.as_str(), s.name.as_str(), s.value.as_str()), (".zapping.com", "sid", "xyz"));
        let h = Cookie::parse_set_cookie("x=1; Path=/", "caucau.zapping.com").unwrap();
        assert_eq!(h.domain, "caucau.zapping.com");
    }

    #[test]
    fn campos_ocultos_del_webplayer() {
        let html = r#"<div class="ih">
  <input id="loginToken" name="loginToken" type="hidden" value="eyJhbGciOiJIUzI1NiJ9.e30.abc">
  <input type="hidden" value="I8b0tAHPQ7aIXx4GCAGMAA" id="uuid" name="uuid">
  <input id="locale" name="locale" type="hidden" value="">
</div>"#;
        assert_eq!(hidden_input(html, "loginToken").as_deref(), Some("eyJhbGciOiJIUzI1NiJ9.e30.abc"));
        assert_eq!(hidden_input(html, "uuid").as_deref(), Some("I8b0tAHPQ7aIXx4GCAGMAA"));
        assert_eq!(hidden_input(html, "locale").as_deref(), Some(""));
        assert_eq!(hidden_input(html, "nada"), None);
    }
}
