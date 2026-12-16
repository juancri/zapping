//! Lógica de la app: sesión, vinculación, heartbeat, programación,
//! reproducción, OSD y teclado. La guía está en guide.rs.
//!
//! Flujo (como Splash.java en el APK):
//! 1. Sin loginToken guardado: pantalla de vinculación (código + QR) hasta que
//!    el usuario ingresa el código en zapping.com/smart.
//! 2. loginWithToken → login en drhouse (playToken) → heartbeat periódico.
//! 3. init (canales filtrados, canal por defecto) → canales con URL → EPG.
//! 4. Se sintoniza el último canal visto.
//!
//! Todo corre en el hilo de GTK; las llamadas de red van a un hilo con
//! `blocking`. Cada sesión tiene un número (`gen`): si mientras se espera una
//! respuesta se cerró la sesión o se reinició, la respuesta se descarta.

use crate::api::{self, Api, Channel, Linked, Show};
use crate::config::{self, Session, Settings};
use crate::cookies;
use crate::weblogin;
use crate::guide::GuideState;
use crate::images::Images;
use crate::mpv::{Event, Mpv, Video};
use crate::style::Style;
use crate::ui::{self, Ui};
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ffi::{c_char, c_int};
use std::rc::{Rc, Weak};
use std::time::Duration;

const BANNER_MS: u64 = 5000;
const VOLUME_MS: u64 = 2500;
const DIGITS_MS: u64 = 1600;
const TOAST_MS: u64 = 6000;
const RETRY_S: u64 = 8;
const VOLUME_STEP: i64 = 5;
const SEEK_S: f64 = 30.0;
/// Segundos que la señal en vivo va detrás del reloj (al pausar o retroceder
/// desde el vivo se arranca desde aquí).
const LIVE_DELAY_S: f64 = 12.0;
const CURSOR_IDLE_MS: u64 = 1500;
const QUALITIES: [(&str, &str); 3] = [("auto", "Automática"), ("high", "Alta"), ("low", "Baja")];

extern "C" {
    fn setlocale(category: c_int, locale: *const c_char) -> *mut c_char;
}
const LC_NUMERIC: c_int = 1;

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// La primera sesión válida de Zapping en los navegadores (perfil más reciente
/// primero) y de dónde salió, o los errores encontrados.
fn scan_browsers(api: &Api) -> Result<(api::WebSession, String), Vec<String>> {
    let (found, mut errors) = cookies::find();
    for f in found {
        if debug() {
            let names: Vec<String> = f.cookies.iter().map(|c| format!("{}@{}", c.name, c.domain)).collect();
            eprintln!("{}: cookies {}", f.source, names.join(", "));
        }
        match api.web_session(&f.cookies, &f.user_agent) {
            Ok(web) => return Ok((web, f.source)),
            Err(e) => errors.push(format!("{}: {e}", f.source)),
        }
    }
    Err(errors)
}

/// Corre `f` en un hilo y espera su resultado sin bloquear la UI.
pub async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    match gio::spawn_blocking(f).await {
        Ok(v) => v,
        Err(e) => std::panic::resume_unwind(e),
    }
}

async fn sleep(secs: f64) {
    glib::timeout_future(Duration::from_millis((secs * 1000.0) as u64)).await;
}

#[derive(Clone, Debug, PartialEq, Default)]
pub enum Mode {
    #[default]
    Live,
    /// El programa en curso desde su comienzo (o desde donde se pausó o
    /// retrocedió).
    StartOver(Show),
    /// Un programa ya emitido (reverse EPG).
    Replay(Show),
}

#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub enum Layer {
    #[default]
    None,
    Guide,
    Menu,
    Settings,
    Pin,
    Confirm,
    Help,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Timer {
    Banner,
    Volume,
    Digits,
    Toast,
    Retry,
    GuideInfo,
    Cursor,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Screen {
    Splash,
    Failed,
    /// Se encontró una sesión en un navegador: ¿usarla?
    Offer,
    Activate,
    Watch,
}

#[derive(Default)]
pub struct State {
    gen: u64,
    screen: Option<Screen>,
    pub channels: Vec<Channel>,
    filtered: HashSet<i64>,
    default_channel: Option<i64>,
    /// Programación por alias de canal, ordenada por inicio.
    pub epg: HashMap<String, Vec<Show>>,
    pub current: Option<i64>,
    previous: Option<i64>,
    pub mode: Mode,
    unlocked: HashSet<i64>,
    /// 0: todos los canales, 1: favoritos.
    pub category: usize,
    pub layer: Layer,
    digits: String,
    hb_done: HashSet<String>,
    position: Option<f64>,
    paused: bool,
    tune_seq: u64,
    errors: u32,
    toast_target: Option<i64>,
    menu_index: usize,
    settings_index: usize,
    pin: String,
    pin_target: Option<(i64, Mode)>,
    pub guide: GuideState,
    /// Hay un login web o una búsqueda en los navegadores en curso.
    web_busy: bool,
    /// La sesión del navegador que se está ofreciendo.
    pending_web: Option<api::WebSession>,
}

pub struct App {
    pub window: adw::ApplicationWindow,
    pub api: Api,
    pub images: Rc<Images>,
    pub mpv: Rc<Mpv>,
    pub ui: Ui,
    pub style: Style,
    pub st: RefCell<State>,
    pub settings: RefCell<Settings>,
    session: RefCell<Session>,
    timers: RefCell<HashMap<Timer, u64>>,
    timer_seq: Cell<u64>,
    muted: Cell<bool>,
    _video: Rc<Video>,
}

fn debug() -> bool {
    std::env::var_os("ZAPPING_DEBUG").is_some_and(|v| !v.is_empty())
}

impl App {
    pub fn new(application: &adw::Application) -> Rc<Self> {
        adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceDark);
        let window = adw::ApplicationWindow::new(application);
        window.set_title(Some("Zapping"));
        window.set_default_size(1600, 900);
        window.add_css_class("zapping");
        let style = Style::new();
        let ui = ui::build();
        window.set_content(Some(&ui.root));

        // mpv exige el locale numérico "C" (GTK ya puso el del usuario).
        unsafe { setlocale(LC_NUMERIC, c"C".as_ptr()) };
        let options = [
            ("vo", "libmpv"),
            ("hwdec", "auto-safe"),
            ("user-agent", api::USER_AGENT),
            ("ytdl", "no"),
            ("osc", "no"),
            ("input-default-bindings", "no"),
            ("input-vo-keyboard", "no"),
            ("terminal", if debug() { "yes" } else { "no" }),
            ("msg-level", if debug() { "all=v" } else { "all=warn" }),
            ("idle", "yes"),
            ("keep-open", "no"),
            ("cache", "yes"),
            ("demuxer-max-bytes", "150MiB"),
            ("network-timeout", "15"),
            ("hls-bitrate", "max"),
            ("slang", "es,spa"),
            ("alang", "es,spa"),
            ("audio-client-name", "Zapping"),
            ("volume-max", "100"),
        ];
        let mpv = match Mpv::new(&options) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        };
        let video = Video::new(mpv.clone());
        ui.watch.set_child(Some(&video.area));

        let api = Api::new();
        let images = Images::new(api.agent());
        let settings: Settings = config::load("settings.json");
        let session: Session = config::load("session.json");
        let app = Rc::new(Self {
            window,
            api,
            images,
            mpv,
            ui,
            style,
            st: RefCell::default(),
            settings: RefCell::new(settings),
            session: RefCell::new(session),
            timers: RefCell::default(),
            timer_seq: Cell::new(0),
            muted: Cell::new(false),
            _video: video,
        });
        app.connect_signals();
        app.apply_audio();
        app.window.fullscreen();
        app.start();
        app
    }

    fn connect_signals(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.mpv.on_event(move |ev| {
            if let Some(app) = weak.upgrade() {
                app.on_mpv(ev);
            }
        });

        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, state| match weak.upgrade() {
            Some(app) if app.on_key(key, state) => glib::Propagation::Stop,
            _ => glib::Propagation::Proceed,
        });
        self.window.add_controller(keys);

        for (button, accept) in [(&self.ui.offer_accept, true), (&self.ui.offer_other, false)] {
            let click = gtk::GestureClick::new();
            let weak = Rc::downgrade(self);
            click.connect_released(move |_, _, _, _| {
                if let Some(app) = weak.upgrade() {
                    if app.st.borrow().screen == Some(Screen::Offer) {
                        app.answer_offer(accept);
                    }
                }
            });
            button.add_controller(click);
        }

        let motion = gtk::EventControllerMotion::new();
        let weak = Rc::downgrade(self);
        motion.connect_motion(move |_, _, _| {
            if let Some(app) = weak.upgrade() {
                app.wake_cursor();
            }
        });
        self.window.add_controller(motion);

        // Escala de los OSD según el tamaño de la ventana (diseñados a 1920×1080).
        let weak = Rc::downgrade(self);
        self.window.add_tick_callback(move |w, _| {
            let Some(app) = weak.upgrade() else { return glib::ControlFlow::Break };
            let (width, height) = (w.width(), w.height());
            if width > 0 && height > 0 {
                let scale = (width as f64 / 1920.0).min(height as f64 / 1080.0);
                if app.style.set_scale(scale) && app.st.borrow().layer == Layer::Guide {
                    app.render_guide();
                }
            }
            glib::ControlFlow::Continue
        });

        // Un segundo: barra de progreso del banner, reloj de la guía, modo.
        let weak = Rc::downgrade(self);
        let mut ticks = 0u32;
        glib::timeout_add_seconds_local(1, move || {
            let Some(app) = weak.upgrade() else { return glib::ControlFlow::Break };
            ticks += 1;
            if app.ui.banner.revealer.reveals_child() {
                app.render_banner();
            }
            app.update_mode();
            if app.st.borrow().layer == Layer::Guide {
                if ticks % 30 == 0 {
                    app.render_guide();
                } else {
                    app.ui.guide.clock.set_text(&app.clock(now()));
                }
            }
            glib::ControlFlow::Continue
        });

        let weak = Rc::downgrade(self);
        self.window.connect_close_request(move |_| {
            if let Some(app) = weak.upgrade() {
                config::save("settings.json", &*app.settings.borrow());
                app.mpv.stop();
            }
            glib::Propagation::Proceed
        });
        self.wake_cursor();
    }

    // --- Timers -----------------------------------------------------------

    /// Corre `f` en `ms`, reemplazando lo que hubiera pendiente con la misma clave.
    pub fn after(self: &Rc<Self>, key: Timer, ms: u64, f: impl FnOnce(&Rc<App>) + 'static) {
        let seq = self.timer_seq.get() + 1;
        self.timer_seq.set(seq);
        self.timers.borrow_mut().insert(key, seq);
        let weak: Weak<App> = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(ms), move || {
            let Some(app) = weak.upgrade() else { return };
            if app.timers.borrow().get(&key) == Some(&seq) {
                app.timers.borrow_mut().remove(&key);
                f(&app);
            }
        });
    }

    pub fn cancel(&self, key: Timer) {
        self.timers.borrow_mut().remove(&key);
    }

    /// Mover el mouse muestra el cursor; quieto, se oculta.
    fn wake_cursor(self: &Rc<Self>) {
        self.window.set_cursor(None);
        self.after(Timer::Cursor, CURSOR_IDLE_MS, |app| app.window.set_cursor_from_name(Some("none")));
    }

    // --- Sesión -------------------------------------------------------------

    fn bump_gen(&self) -> u64 {
        let mut st = self.st.borrow_mut();
        st.gen += 1;
        st.gen
    }

    fn stale(&self, gen: u64) -> bool {
        self.st.borrow().gen != gen
    }

    fn save_session(&self) {
        config::save("session.json", &*self.session.borrow());
    }

    pub fn save_settings(&self) {
        config::save("settings.json", &*self.settings.borrow());
    }

    /// (Re)inicia todo: vinculación o inicio de sesión, canales y EPG.
    pub fn start(self: &Rc<Self>) {
        let gen = self.bump_gen();
        self.mpv.stop();
        self.close_layer();
        for r in [&self.ui.banner.revealer, &self.ui.volume.revealer, &self.ui.toast.revealer, &self.ui.mode, &self.ui.digits] {
            r.set_reveal_child(false);
        }
        {
            let mut st = self.st.borrow_mut();
            st.channels.clear();
            st.current = None;
            st.mode = Mode::Live;
        }
        self.splash("Conectando…", "");
        let app = self.clone();
        glib::spawn_future_local(async move { app.connect_session(gen).await });
    }

    fn splash(&self, status: &str, hint: &str) {
        self.st.borrow_mut().screen = Some(Screen::Splash);
        self.ui.splash_status.set_text(status);
        self.ui.splash_hint.set_text(hint);
        self.ui.splash_spinner.set_visible(true);
        self.ui.stack.set_visible_child_name("splash");
    }

    fn fail(&self, message: &str) {
        self.splash(message, "Enter para reintentar · q para salir");
        self.ui.splash_spinner.set_visible(false);
        self.st.borrow_mut().screen = Some(Screen::Failed);
    }

    /// Hasta 3 intentos de una llamada a la API. None si la sesión cambió.
    async fn retry<T: Send + 'static>(&self, gen: u64, f: impl Fn() -> api::R<T> + Send + Sync + Clone + 'static) -> Option<api::R<T>> {
        let mut last = Err(String::new());
        for attempt in 0..3 {
            let call = f.clone();
            last = blocking(call).await;
            if self.stale(gen) {
                return None;
            }
            if last.is_ok() {
                break;
            }
            if attempt < 2 {
                sleep(2.0 + attempt as f64 * 2.0).await;
            }
        }
        Some(last)
    }

    async fn connect_session(self: Rc<Self>, gen: u64) {
        let Some(token) = self.session.borrow().login_token.clone() else {
            return self.offer_browser_session(gen).await;
        };
        {
            let s = self.session.borrow();
            self.api.set_device(s.device, s.uuid.clone(), s.user_agent.clone());
            // Los streams de la web también están ligados al User-Agent de la
            // sesión (con otro responden 403).
            let ua = match (s.device, &s.user_agent) {
                (api::Device::Web, Some(ua)) if !ua.is_empty() => ua.clone(),
                _ => api::USER_AGENT.to_string(),
            };
            self.mpv.set("user-agent", &ua);
        }
        self.api.set_login_token(Some(token.clone()));

        let api = self.api.clone();
        let t = token.clone();
        let user = match self.retry(gen, move || api.login_with_token(&t)).await {
            None => return,
            Some(Ok(Some(user))) => user,
            Some(Ok(None)) => {
                // El token ya no vale: hay que volver a vincular.
                self.session.borrow_mut().login_token = None;
                self.save_session();
                self.api.set_login_token(None);
                return self.activate(gen).await;
            }
            Some(Err(e)) => return self.fail(&format!("No se pudo conectar con Zapping. {e}")),
        };
        let hello = if user.first_name.is_empty() { "Iniciando sesión…".to_string() } else { format!("Hola, {}", user.first_name) };
        self.splash(&hello, "");

        let api = self.api.clone();
        let uuid = self.session.borrow().uuid.clone();
        let t = token.clone();
        match self.retry(gen, move || api.login_house(&t, uuid.as_deref())).await {
            None => return,
            Some(Ok(play)) => self.api.set_play_token(Some(play)),
            Some(Err(e)) => return self.fail(&format!("No se pudo iniciar la sesión. {e}")),
        }
        self.heartbeat_loop(gen);

        let api = self.api.clone();
        let init = blocking(move || api.init()).await.unwrap_or_default();
        if self.stale(gen) {
            return;
        }
        {
            let mut st = self.st.borrow_mut();
            st.filtered = init.filtered.into_iter().collect();
            st.default_channel = init.default_channel;
        }

        self.splash("Cargando canales…", "");
        let channels = match self.fetch_channels(gen).await {
            None => return,
            Some(Ok(list)) if !list.is_empty() => list,
            Some(Ok(_)) => return self.fail("Tu cuenta no tiene canales disponibles."),
            Some(Err(e)) => return self.fail(&format!("No se pudo obtener la lista de canales. {e}")),
        };
        self.st.borrow_mut().channels = channels;
        self.epg_loop(gen);

        self.st.borrow_mut().screen = Some(Screen::Watch);
        self.ui.stack.set_visible_child_name("watch");
        let first = {
            let st = self.st.borrow();
            let exists = |id: &i64| st.channels.iter().any(|c| c.id == *id);
            self.settings
                .borrow()
                .last_channel
                .filter(exists)
                .or(st.default_channel.filter(exists))
                .or(st.channels.first().map(|c| c.id))
        };
        if let Some(id) = first {
            self.tune(id, Mode::Live);
        }
    }

    async fn fetch_channels(&self, gen: u64) -> Option<api::R<Vec<Channel>>> {
        let api = self.api.clone();
        let (quality, hevc, ll) = {
            let s = self.settings.borrow();
            (s.quality.clone(), s.hevc, s.low_latency)
        };
        let result = self.retry(gen, move || api.channels(&quality, hevc, ll)).await?;
        let filtered = self.st.borrow().filtered.clone();
        Some(result.map(|list| list.into_iter().filter(|c| !filtered.contains(&c.id)).collect()))
    }

    /// Vuelve a pedir los canales (cambió la calidad, un pedido del servidor…)
    /// y retoma el canal actual.
    pub fn reload_channels(self: &Rc<Self>) {
        let gen = self.st.borrow().gen;
        let app = self.clone();
        glib::spawn_future_local(async move {
            match app.fetch_channels(gen).await {
                Some(Ok(list)) if !list.is_empty() => {
                    app.st.borrow_mut().channels = list;
                    app.retune();
                }
                Some(Err(e)) => app.toast("No se pudo actualizar la lista de canales", &e, None),
                _ => {}
            }
        });
    }

    async fn activate(self: Rc<Self>, gen: u64) {
        self.st.borrow_mut().screen = Some(Screen::Activate);
        self.ui.stack.set_visible_child_name("activate");
        self.ui.activate_error.set_text("");
        {
            // El código de Smart TV es de la API de Android TV.
            let mut s = self.session.borrow_mut();
            if s.device != api::Device::AndroidTv {
                s.device = api::Device::AndroidTv;
                s.uuid = None;
            }
        }
        self.api.set_device(api::Device::AndroidTv, None, None);
        loop {
            for d in &self.ui.code {
                d.set_text("·");
            }
            self.ui.activate_status.set_text("Pidiendo un código…");
            let api = self.api.clone();
            let uuid = self.session.borrow().uuid.clone();
            let result = blocking(move || api.get_code(uuid.as_deref())).await;
            if self.stale(gen) {
                return;
            }
            let (code, uuid) = match result {
                Ok(v) => v,
                Err(e) => {
                    self.ui.activate_error.set_text(&format!("No se pudo obtener un código. {e}"));
                    sleep(10.0).await;
                    if self.stale(gen) {
                        return;
                    }
                    continue;
                }
            };
            self.session.borrow_mut().uuid = Some(uuid);
            self.save_session();
            for (d, c) in self.ui.code.iter().zip(code.chars()) {
                d.set_text(&c.to_string());
            }
            self.ui.qr.set_paintable(qr_texture(&format!("{}{code}", api::LINK_URL)).as_ref());
            self.ui.activate_status.set_text("Esperando que ingreses el código. Se actualiza solo.");

            // Como ActivateActivity: se pregunta cada nextQuery segundos, hasta 200
            // veces; después se pide un código nuevo.
            for _ in 0..200 {
                let api = self.api.clone();
                let c = code.clone();
                let result = blocking(move || api.check_linked(&c)).await;
                if self.stale(gen) {
                    return;
                }
                let wait = match result {
                    Ok(Linked::Token(token)) => {
                        self.ui.activate_error.set_text("");
                        {
                            let mut s = self.session.borrow_mut();
                            s.login_token = Some(token);
                            s.device = api::Device::AndroidTv;
                        }
                        self.save_session();
                        self.start();
                        return;
                    }
                    Ok(Linked::Waiting(secs)) => {
                        self.ui.activate_error.set_text("");
                        secs as f64
                    }
                    Err(e) => {
                        self.ui.activate_error.set_text(&e);
                        5.0
                    }
                };
                sleep(wait).await;
                if self.stale(gen) {
                    return;
                }
            }
        }
    }

    /// Abre la página de login de Zapping en una ventana (correo y clave,
    /// Google, Apple) y, al terminar, toma la sesión de la web.
    fn web_login(self: &Rc<Self>) {
        if self.st.borrow().web_busy {
            return;
        }
        self.st.borrow_mut().web_busy = true;
        // Pantalla completa, la ventana de login quedaría detrás.
        self.window.unfullscreen();
        let gen = self.st.borrow().gen;
        let weak = Rc::downgrade(self);
        weblogin::open(&self.window, move |cookies| {
            let Some(app) = weak.upgrade() else { return };
            match cookies {
                Some((jar, user_agent)) => {
                    let app2 = app.clone();
                    glib::spawn_future_local(async move {
                        app2.ui.activate_error.set_text("");
                        app2.ui.activate_status.set_text("Tomando la sesión de la web…");
                        let api = app2.api.clone();
                        let result = blocking(move || api.web_session(&jar, &user_agent)).await;
                        app2.st.borrow_mut().web_busy = false;
                        match result {
                            Ok(web) => app2.use_web_session(web),
                            Err(e) if !app2.stale(gen) => {
                                app2.ui.activate_error.set_text(&format!("No se pudo iniciar sesión. {e}"));
                            }
                            Err(_) => {}
                        }
                    });
                }
                None => app.st.borrow_mut().web_busy = false,
            }
        });
    }

    /// Sin sesión: primero se busca una de Zapping en Firefox o Chrome y se
    /// ofrece usarla; si no hay (o no se quiere), se pasa a vincular con código
    /// o a iniciar sesión con correo y clave.
    async fn offer_browser_session(self: Rc<Self>, gen: u64) {
        self.splash("Buscando tu sesión de Zapping en Firefox y Chrome…", "");
        let api = self.api.clone();
        let result = blocking(move || scan_browsers(&api)).await;
        if self.stale(gen) {
            return;
        }
        match result {
            Ok((web, source)) => {
                self.ui.offer_source.set_text(&format!("Encontramos tu sesión de Zapping en {source}."));
                self.st.borrow_mut().pending_web = Some(web);
                self.st.borrow_mut().screen = Some(Screen::Offer);
                self.ui.stack.set_visible_child_name("offer");
                // Leer el llavero puede haber abierto un diálogo que se quedó
                // con el foco del teclado.
                self.window.present();
            }
            Err(errors) => {
                if debug() {
                    for e in errors {
                        eprintln!("Sesión del navegador: {e}");
                    }
                }
                self.activate(gen).await;
            }
        }
    }

    /// En la oferta de la sesión del navegador: usarla o seguir sin ella.
    fn answer_offer(self: &Rc<Self>, accept: bool) {
        let pending = self.st.borrow_mut().pending_web.take();
        match pending {
            Some(web) if accept => self.use_web_session(web),
            _ => {
                let gen = self.st.borrow().gen;
                let app = self.clone();
                glib::spawn_future_local(async move { app.activate(gen).await });
            }
        }
    }

    fn use_web_session(self: &Rc<Self>, web: api::WebSession) {
        {
            let mut s = self.session.borrow_mut();
            s.login_token = Some(web.login_token);
            s.uuid = web.uuid;
            s.user_agent = Some(web.user_agent);
            s.device = api::Device::Web;
        }
        self.save_session();
        self.window.fullscreen();
        self.start();
    }

    pub fn logout(self: &Rc<Self>) {
        {
            let mut s = self.session.borrow_mut();
            s.login_token = None;
            if s.device == api::Device::Web {
                s.uuid = None;
                s.user_agent = None;
                s.device = api::Device::AndroidTv;
            }
        }
        self.save_session();
        self.api.set_login_token(None);
        self.api.set_play_token(None);
        self.start();
    }

    // --- Heartbeat ------------------------------------------------------------

    /// Heartbeat a drhouse cada nextHB segundos (15 por defecto). La respuesta
    /// puede traer pedidos para el equipo.
    fn heartbeat_loop(self: &Rc<Self>, gen: u64) {
        let app = self.clone();
        glib::spawn_future_local(async move {
            let mut delay = 15;
            loop {
                if let Some(token) = app.api.play_token() {
                    let api = app.api.clone();
                    let result = blocking(move || api.heartbeat(&token)).await;
                    if app.stale(gen) {
                        return;
                    }
                    match result {
                        Ok(hb) => {
                            delay = hb.next.unwrap_or(delay);
                            if hb.ok {
                                for request in hb.requests {
                                    app.handle_request(&request);
                                }
                            }
                        }
                        Err(e) => eprintln!("heartbeat: {e}"),
                    }
                }
                sleep(delay as f64).await;
                if app.stale(gen) {
                    return;
                }
            }
        });
    }

    /// Pedidos del servidor (ver Zapping.java, heartbeatToDrHouse): cada uno
    /// trae id, action, data (JSON, a veces como texto) y una vigencia.
    fn handle_request(self: &Rc<Self>, request: &Value) {
        if self.st.borrow().screen != Some(Screen::Watch) {
            return;
        }
        let text = |k: &str| request.get(k).and_then(|v| v.as_str().map(String::from).or_else(|| v.as_i64().map(|n| n.to_string())));
        let (Some(id), Some(action)) = (text("id"), text("action")) else { return };
        if !self.st.borrow_mut().hb_done.insert(id) {
            return;
        }
        let end = text("endtime").or_else(|| text("endTime")).and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
        if end > 0 && end < now() {
            return;
        }
        let data = match request.get("data") {
            Some(Value::String(s)) => serde_json::from_str(s).unwrap_or(Value::Null),
            Some(v) => v.clone(),
            None => Value::Null,
        };
        let field = |keys: &[&str]| {
            keys.iter().find_map(|k| data.get(*k).and_then(|v| v.as_str().map(String::from).or_else(|| v.as_i64().map(|n| n.to_string()))))
        };
        let media = |keys: &[&str]| {
            let value = field(keys)?;
            let st = self.st.borrow();
            st.channels.iter().find(|c| c.id.to_string() == value || c.alias == value).map(|c| c.id)
        };
        match action.as_str() {
            "close_session" => self.logout(),
            "restart_app" => self.start(),
            "reload_channelslist" => self.reload_channels(),
            "force_channel_change" => {
                if let Some(id) = media(&["destinationMedia", "media", "media_id", "mediaId", "id"]) {
                    self.tune(id, Mode::Live);
                }
            }
            "notification_change_channel" => {
                let target = media(&["destinationMedia", "media", "media_id"]);
                let title = field(&["title"]).unwrap_or_else(|| "Zapping".into());
                let body = field(&["message", "subtitle"]).unwrap_or_default();
                self.toast(&title, &body, target);
            }
            "force_change_settings" => {
                {
                    let mut s = self.settings.borrow_mut();
                    if let Some(q) = field(&["quality"]).filter(|q| QUALITIES.iter().any(|(k, _)| k == q)) {
                        s.quality = q;
                    }
                    let on = |k: &str| field(&[k]).map(|v| v == "1" || v == "true");
                    s.hevc = on("hevcEnabled").unwrap_or(s.hevc);
                    s.low_latency = on("llEnabled").unwrap_or(s.low_latency);
                    s.subtitles = on("playWithSubs").unwrap_or(s.subtitles);
                }
                self.save_settings();
                self.reload_channels();
            }
            other => {
                if debug() {
                    eprintln!("heartbeat: pedido sin soporte {other}: {data}");
                }
            }
        }
    }

    // --- Programación ---------------------------------------------------------

    fn epg_loop(self: &Rc<Self>, gen: u64) {
        let app = self.clone();
        glib::spawn_future_local(async move {
            loop {
                let api = app.api.clone();
                let result = blocking(move || api.now_playing()).await;
                if app.stale(gen) {
                    return;
                }
                let delay = match result {
                    Ok((epg, next)) => {
                        {
                            let mut st = app.st.borrow_mut();
                            for (alias, list) in epg {
                                merge_shows(st.epg.entry(alias).or_default(), list);
                            }
                        }
                        if app.ui.banner.revealer.reveals_child() {
                            app.render_banner();
                        }
                        if app.st.borrow().layer == Layer::Guide {
                            app.render_guide();
                        }
                        next as f64 / 1000.0
                    }
                    Err(e) => {
                        eprintln!("EPG: {e}");
                        30.0
                    }
                };
                sleep(delay).await;
                if app.stale(gen) {
                    return;
                }
            }
        });
    }

    pub fn show_at(&self, alias: &str, at: i64) -> Option<Show> {
        let st = self.st.borrow();
        st.epg.get(alias)?.iter().find(|s| s.start <= at && at < s.end).cloned()
    }

    fn show_after(&self, alias: &str, at: i64) -> Option<Show> {
        let st = self.st.borrow();
        st.epg.get(alias)?.iter().find(|s| s.start >= at).cloned()
    }

    // --- Canales --------------------------------------------------------------

    pub fn channel(&self, id: i64) -> Option<Channel> {
        self.st.borrow().channels.iter().find(|c| c.id == id).cloned()
    }

    pub fn current(&self) -> Option<Channel> {
        let id = self.st.borrow().current?;
        self.channel(id)
    }

    pub fn is_favorite(&self, id: i64) -> bool {
        self.settings.borrow().favorites.contains(&id)
    }

    /// Canales de la categoría elegida (todos o favoritos), en orden.
    pub fn category_channels(&self) -> Vec<Channel> {
        let st = self.st.borrow();
        if st.category == 1 {
            let favs = &self.settings.borrow().favorites;
            let list: Vec<Channel> = st.channels.iter().filter(|c| favs.contains(&c.id)).cloned().collect();
            if !list.is_empty() {
                return list;
            }
        }
        st.channels.clone()
    }

    fn step_channel(self: &Rc<Self>, delta: i64) {
        let list = self.category_channels();
        if list.is_empty() {
            return;
        }
        let current = self.st.borrow().current;
        let n = list.len() as i64;
        let i = match list.iter().position(|c| Some(c.id) == current) {
            Some(i) => (i as i64 + delta).rem_euclid(n),
            None => 0,
        };
        self.tune(list[i as usize].id, Mode::Live);
    }

    /// URL del stream, como setMediaHref en MainActivity: con el playToken si
    /// el canal lo pide, y los parámetros de "desde el inicio" o repetición.
    fn stream_url(&self, ch: &Channel, mode: &Mode) -> String {
        let subs = self.settings.borrow().subtitles;
        let mut url = if subs && !ch.url_sub.is_empty() { ch.url_sub.clone() } else { ch.url.clone() };
        let mut add = |param: String| {
            url.push(if url.contains('?') { '&' } else { '?' });
            url.push_str(&param);
        };
        if ch.token == "a" {
            add(format!("token={}", self.api.play_token().unwrap_or_default()));
        }
        match mode {
            Mode::Live => {}
            Mode::StartOver(s) => add(format!("startTime={}", s.start)),
            Mode::Replay(s) => add(format!("startTime={}&endTime={}", s.start, s.end)),
        }
        url
    }

    pub fn tune(self: &Rc<Self>, id: i64, mode: Mode) {
        self.tune_at(id, mode, None, false);
    }

    /// Sintoniza un canal. `offset`: segundos desde el inicio del stream (para
    /// "desde el inicio" y repetición).
    pub fn tune_at(self: &Rc<Self>, id: i64, mode: Mode, offset: Option<f64>, paused: bool) {
        let Some(ch) = self.channel(id) else { return };
        if ch.parental && !self.st.borrow().unlocked.contains(&id) {
            self.open_pin(id, mode);
            return;
        }
        let seq = {
            let mut st = self.st.borrow_mut();
            if st.current != Some(id) {
                st.previous = st.current;
            }
            st.current = Some(id);
            st.mode = mode.clone();
            st.position = offset;
            st.paused = paused;
            st.tune_seq += 1;
            st.tune_seq
        };
        self.cancel(Timer::Retry);
        if mode == Mode::Live {
            self.settings.borrow_mut().last_channel = Some(id);
            self.save_settings();
        }
        let url = self.stream_url(&ch, &mode);
        if debug() {
            eprintln!("play {} ({}): {url}", ch.name, ch.id);
        }
        self.ui.lock.set_visible(false);
        self.set_status(Some("Cargando…"), true);
        let subs = self.settings.borrow().subtitles;
        self.mpv.set("sid", if subs { "auto" } else { "no" });
        self.mpv.load(&url, offset, paused);
        self.apply_audio();
        self.show_banner();
        self.update_mode();

        // playcanal: avisa al servidor y dice si el canal está fuera del plan.
        let api = self.api.clone();
        let quality = self.settings.borrow().quality.clone();
        let app = self.clone();
        glib::spawn_future_local(async move {
            let locked = blocking(move || api.play_canal(id, subs, &quality)).await;
            if app.st.borrow().tune_seq != seq {
                return;
            }
            if let Ok(Some(true)) = locked {
                app.show_locked(&ch);
            }
        });
    }

    /// Vuelve a abrir el canal actual en el mismo modo y posición.
    fn retune(self: &Rc<Self>) {
        let (current, mode, position) = {
            let st = self.st.borrow();
            (st.current, st.mode.clone(), st.position)
        };
        if let Some(id) = current {
            let offset = if mode == Mode::Live { None } else { position };
            self.tune_at(id, mode, offset, false);
        }
    }

    fn show_locked(&self, ch: &Channel) {
        self.mpv.stop();
        self.set_status(None, false);
        self.ui.lock_icon.set_icon_name(Some("system-lock-screen-symbolic"));
        self.ui.lock_title.set_text("Este canal no está en tu plan");
        self.ui.lock_body.set_text(&format!(
            "{} no forma parte de tu suscripción. Puedes cambiar tu plan en zappingtv.com/micuenta.",
            ch.name
        ));
        self.ui.lock.set_visible(true);
    }

    fn set_status(&self, text: Option<&str>, spinner: bool) {
        self.ui.status.set_visible(text.is_some());
        self.ui.status_label.set_text(text.unwrap_or_default());
        self.ui.status_spinner.set_visible(spinner);
    }

    fn on_mpv(self: &Rc<Self>, ev: Event) {
        match ev {
            Event::PlaybackRestart => {
                self.st.borrow_mut().errors = 0;
                self.set_status(None, false);
            }
            Event::FileLoaded => {}
            Event::EndFile { eof, error } => self.on_end(eof, error),
            Event::Flag("paused-for-cache", waiting) => {
                if self.st.borrow().current.is_some() && !self.ui.lock.is_visible() {
                    self.set_status(waiting.then_some("Cargando…"), true);
                }
            }
            Event::Flag("pause", paused) => {
                self.st.borrow_mut().paused = paused;
                self.update_mode();
            }
            Event::Double("time-pos", pos) => {
                if pos.is_some() {
                    self.st.borrow_mut().position = pos;
                }
            }
            _ => {}
        }
    }

    fn on_end(self: &Rc<Self>, eof: bool, error: Option<String>) {
        let (id, mode) = {
            let st = self.st.borrow();
            let Some(id) = st.current else { return };
            (id, st.mode.clone())
        };
        if self.ui.lock.is_visible() {
            return;
        }
        if eof && mode != Mode::Live {
            let title = if matches!(mode, Mode::Replay(_)) { "Terminó el programa" } else { "Llegaste al vivo" };
            self.toast(title, "Volviendo a la señal en vivo.", None);
            self.tune(id, Mode::Live);
            return;
        }
        if debug() {
            eprintln!("fin del stream: eof={eof} error={error:?}");
        }
        let errors = {
            let mut st = self.st.borrow_mut();
            st.errors += 1;
            st.errors
        };
        self.set_status(Some(&format!("Sin señal · reintentando en {RETRY_S} s")), false);
        let seq = self.st.borrow().tune_seq;
        self.after(Timer::Retry, RETRY_S * 1000, move |app| {
            if app.st.borrow().tune_seq != seq {
                return;
            }
            // Si falla seguido, puede que el playToken haya vencido: se pide otro.
            if errors >= 2 {
                app.renew_play_token();
            } else {
                app.retune();
            }
        });
    }

    fn renew_play_token(self: &Rc<Self>) {
        let app = self.clone();
        let gen = self.st.borrow().gen;
        glib::spawn_future_local(async move {
            let token = app.session.borrow().login_token.clone().unwrap_or_default();
            let uuid = app.session.borrow().uuid.clone();
            let api = app.api.clone();
            let result = blocking(move || api.login_house(&token, uuid.as_deref())).await;
            if app.stale(gen) {
                return;
            }
            if let Ok(play) = result {
                app.api.set_play_token(Some(play));
            }
            app.retune();
        });
    }

    // --- Audio --------------------------------------------------------------

    fn apply_audio(&self) {
        self.mpv.set("volume", &self.settings.borrow().volume.to_string());
        self.mpv.set("mute", if self.muted.get() { "yes" } else { "no" });
    }

    fn change_volume(self: &Rc<Self>, delta: i64) {
        {
            let mut s = self.settings.borrow_mut();
            s.volume = (s.volume + delta).clamp(0, 100);
        }
        // Como en un televisor: subir o bajar el volumen quita el silencio.
        self.muted.set(false);
        self.apply_audio();
        self.save_settings();
        self.show_volume();
    }

    fn toggle_mute(self: &Rc<Self>) {
        self.muted.set(!self.muted.get());
        self.apply_audio();
        self.show_volume();
        if self.ui.banner.revealer.reveals_child() {
            self.render_banner();
        }
    }

    fn show_volume(self: &Rc<Self>) {
        let v = &self.ui.volume;
        let muted = self.muted.get();
        let volume = self.settings.borrow().volume;
        v.icon.set_icon_name(Some(if muted { "audio-volume-muted-symbolic" } else { "audio-volume-high-symbolic" }));
        v.label.set_text(if muted { "MUTE" } else { "Volumen" });
        v.value.set_text(&volume.to_string());
        v.progress.set_fraction(volume as f64 / 100.0);
        if muted {
            v.root.add_css_class("muted");
        } else {
            v.root.remove_css_class("muted");
        }
        v.revealer.set_reveal_child(true);
        self.after(Timer::Volume, VOLUME_MS, |app| app.ui.volume.revealer.set_reveal_child(false));
    }

    // --- OSD ------------------------------------------------------------------

    /// Hora según el ajuste: 18:30 o 6:30 p. m.
    pub fn clock(&self, t: i64) -> String {
        let Ok(dt) = glib::DateTime::from_unix_local(t) else { return String::new() };
        let (h, m) = (dt.hour(), dt.minute());
        if self.settings.borrow().clock24 {
            format!("{h:02}:{m:02}")
        } else {
            let h12 = if h % 12 == 0 { 12 } else { h % 12 };
            format!("{h12}:{m:02} {}", if h < 12 { "a. m." } else { "p. m." })
        }
    }

    pub fn show_banner(self: &Rc<Self>) {
        self.render_banner();
        self.ui.banner.revealer.set_reveal_child(true);
        self.ui.volume.root.add_css_class("raised");
        self.after(Timer::Banner, BANNER_MS, |app| app.hide_banner());
    }

    fn hide_banner(&self) {
        self.cancel(Timer::Banner);
        self.ui.banner.revealer.set_reveal_child(false);
        self.ui.volume.root.remove_css_class("raised");
    }

    /// Banner de canal: logo, número, nombre e insignias a la izquierda; a la
    /// derecha el programa, su horario y progreso y lo que sigue. Siempre con el
    /// mismo formato, para leerlo de un vistazo al hacer zapping.
    pub fn render_banner(&self) {
        let Some(ch) = self.current() else { return };
        let b = &self.ui.banner;
        let (mode, position, category) = {
            let st = self.st.borrow();
            (st.mode.clone(), st.position.unwrap_or(0.0), st.category)
        };
        self.images.show(&b.logo, Some(&ch.logo_url()), true);
        b.category.set_text(if category == 1 { "Favoritos" } else { "" });
        b.category.set_visible(category == 1);
        b.number.set_text(&ch.number.to_string());
        b.name.set_text(&ch.name);
        let (badge, class) = match mode {
            Mode::Live => ("EN VIVO", "badge-live"),
            Mode::StartOver(_) => ("DESDE EL INICIO", "badge-accent"),
            Mode::Replay(_) => ("REPETICIÓN", "badge-accent"),
        };
        b.mode.set_text(badge);
        b.mode.set_css_classes(&["badge", class]);
        b.hd.set_visible(ch.has_hd);
        b.cc.set_visible(self.settings.borrow().subtitles && ch.has_sub);
        b.star.set_visible(self.is_favorite(ch.id));
        b.mute.set_visible(self.muted.get());

        let t = now();
        let (show, at) = match &mode {
            Mode::Live => (self.show_at(&ch.alias, t), t),
            Mode::StartOver(s) | Mode::Replay(s) => (Some(s.clone()), s.start + position as i64),
        };
        let Some(show) = show else {
            b.title.set_text("Sin información del programa");
            b.title.add_css_class("empty");
            b.episode.set_visible(false);
            b.meta.set_visible(false);
            b.next.set_visible(false);
            return;
        };
        b.title.remove_css_class("empty");
        b.title.set_text(&show.title);
        let episode = show.episode_line();
        b.episode.set_visible(episode.is_some());
        b.episode.set_text(episode.as_deref().unwrap_or_default());
        b.meta.set_visible(true);
        b.time.set_text(&format!("{} – {}", self.clock(show.start), self.clock(show.end)));
        let duration = (show.end - show.start).max(1) as f64;
        b.progress.set_fraction(((at - show.start) as f64 / duration).clamp(0.0, 1.0));
        let next = match &mode {
            Mode::Live => {
                b.left.set_text(&format!("{} min", ((show.end - t) as f64 / 60.0).ceil().max(0.0)));
                self.show_after(&ch.alias, show.end).map(|n| format!("A continuación: {} {}", self.clock(n.start), n.title))
            }
            Mode::StartOver(_) => {
                b.left.set_text(&format!("−{} del vivo", duration_text((t - at).max(0))));
                Some("e: volver al vivo · ←→: retroceder o adelantar".to_string())
            }
            Mode::Replay(_) => {
                b.left.set_text(&format!("quedan {}", duration_text((show.end - at).max(0))));
                Some("e: volver al vivo · ←→: retroceder o adelantar".to_string())
            }
        };
        b.next.set_visible(next.is_some());
        b.next.set_text(next.as_deref().unwrap_or_default());
    }

    /// Indicador arriba a la izquierda fuera del vivo: modo y posición.
    fn update_mode(&self) {
        let (mode, position, paused) = {
            let st = self.st.borrow();
            (st.mode.clone(), st.position.unwrap_or(0.0), st.paused)
        };
        let ui = &self.ui;
        let text = match &mode {
            Mode::Live => {
                ui.mode.set_reveal_child(false);
                return;
            }
            Mode::StartOver(s) => format!("−{}", duration_text((now() - s.start - position as i64).max(0))),
            Mode::Replay(s) => format!("{} / {}", duration_text(position as i64), duration_text(s.end - s.start)),
        };
        ui.mode_badge.set_text(if paused {
            "EN PAUSA"
        } else if matches!(mode, Mode::Replay(_)) {
            "REPETICIÓN"
        } else {
            "DESDE EL INICIO"
        });
        ui.mode_badge.set_css_classes(&["badge", if paused { "badge-outline" } else { "badge-accent" }]);
        ui.mode_time.set_text(&text);
        ui.mode.set_reveal_child(true);
    }

    pub fn toast(self: &Rc<Self>, title: &str, body: &str, target: Option<i64>) {
        let t = &self.ui.toast;
        t.title.set_text(title);
        t.body.set_text(body);
        t.body.set_visible(!body.is_empty());
        let hint = target.and_then(|id| self.channel(id)).map(|c| format!("Enter: cambiar a {}", c.name));
        t.hint.set_visible(hint.is_some());
        t.hint.set_text(hint.as_deref().unwrap_or_default());
        self.st.borrow_mut().toast_target = target;
        t.revealer.set_reveal_child(true);
        self.after(Timer::Toast, TOAST_MS, |app| {
            app.ui.toast.revealer.set_reveal_child(false);
            app.st.borrow_mut().toast_target = None;
        });
    }

    fn hide_toast(&self) {
        self.cancel(Timer::Toast);
        self.ui.toast.revealer.set_reveal_child(false);
        self.st.borrow_mut().toast_target = None;
    }

    // --- Número de canal tecleado ------------------------------------------

    fn type_digit(self: &Rc<Self>, d: char) {
        let digits = {
            let mut st = self.st.borrow_mut();
            if st.digits.len() >= 3 {
                st.digits.clear();
            }
            st.digits.push(d);
            st.digits.clone()
        };
        self.ui.digits_label.set_text(&digits);
        self.ui.digits.set_reveal_child(true);
        self.after(Timer::Digits, DIGITS_MS, |app| app.commit_digits());
    }

    fn commit_digits(self: &Rc<Self>) {
        self.cancel(Timer::Digits);
        let digits = std::mem::take(&mut self.st.borrow_mut().digits);
        self.ui.digits.set_reveal_child(false);
        let Ok(n) = digits.parse::<i64>() else { return };
        let id = self.st.borrow().channels.iter().find(|c| c.number == n).map(|c| c.id);
        match id {
            Some(id) => self.tune(id, Mode::Live),
            None => self.toast(&format!("No hay canal {n}"), "", None),
        }
    }

    // --- Desde el inicio, pausa y adelantar/retroceder --------------------

    /// El programa en curso del canal actual, si el canal permite verlo desde
    /// el inicio.
    fn start_over_show(self: &Rc<Self>, ch: &Channel) -> Option<Show> {
        if !ch.start_over && ch.reverse_epg <= 0 {
            self.toast("Este canal no permite retroceder", "Solo se puede ver en vivo.", None);
            return None;
        }
        let show = self.show_at(&ch.alias, now());
        if show.is_none() {
            self.toast("No se sabe qué programa está al aire", "Sin programación no se puede retroceder.", None);
        }
        show
    }

    fn from_start(self: &Rc<Self>) {
        let Some(ch) = self.current() else { return };
        let mode = self.st.borrow().mode.clone();
        match mode {
            Mode::Live => {
                if let Some(show) = self.start_over_show(&ch) {
                    self.tune_at(ch.id, Mode::StartOver(show), Some(0.0), false);
                }
            }
            _ => self.mpv.command(&["seek", "0", "absolute"]),
        }
    }

    fn toggle_pause(self: &Rc<Self>) {
        let Some(ch) = self.current() else { return };
        let mode = self.st.borrow().mode.clone();
        if mode != Mode::Live {
            self.mpv.command(&["cycle", "pause"]);
            return;
        }
        if let Some(show) = self.start_over_show(&ch) {
            let offset = ((now() - show.start) as f64 - LIVE_DELAY_S).max(0.0);
            self.tune_at(ch.id, Mode::StartOver(show), Some(offset), true);
        }
    }

    fn seek(self: &Rc<Self>, delta: f64) {
        let Some(ch) = self.current() else { return };
        let (mode, position) = {
            let st = self.st.borrow();
            (st.mode.clone(), st.position.unwrap_or(0.0))
        };
        match mode {
            Mode::Live => {
                if delta > 0.0 {
                    return;
                }
                if let Some(show) = self.start_over_show(&ch) {
                    let offset = ((now() - show.start) as f64 - LIVE_DELAY_S + delta).max(0.0);
                    self.tune_at(ch.id, Mode::StartOver(show), Some(offset), false);
                }
            }
            Mode::StartOver(show) => {
                let target = (position + delta).max(0.0);
                if target >= (now() - show.start) as f64 - LIVE_DELAY_S {
                    self.tune(ch.id, Mode::Live);
                } else {
                    self.mpv.command(&["seek", &format!("{target:.0}"), "absolute"]);
                    self.st.borrow_mut().position = Some(target);
                }
            }
            Mode::Replay(show) => {
                let target = (position + delta).clamp(0.0, (show.end - show.start) as f64 - 1.0);
                self.mpv.command(&["seek", &format!("{target:.0}"), "absolute"]);
                self.st.borrow_mut().position = Some(target);
            }
        }
        self.update_mode();
        self.show_banner();
    }

    fn back_to_live(self: &Rc<Self>) {
        let (current, mode) = {
            let st = self.st.borrow();
            (st.current, st.mode.clone())
        };
        if let (Some(id), false) = (current, mode == Mode::Live) {
            self.tune(id, Mode::Live);
        }
    }

    fn toggle_favorite(self: &Rc<Self>) {
        let Some(ch) = self.current() else { return };
        let added = {
            let mut s = self.settings.borrow_mut();
            if let Some(i) = s.favorites.iter().position(|&f| f == ch.id) {
                s.favorites.remove(i);
                false
            } else {
                s.favorites.push(ch.id);
                true
            }
        };
        self.save_settings();
        self.toast(if added { "Agregado a favoritos" } else { "Quitado de favoritos" }, &ch.name, None);
        self.show_banner();
    }

    fn toggle_subtitles(self: &Rc<Self>) {
        let on = {
            let mut s = self.settings.borrow_mut();
            s.subtitles = !s.subtitles;
            s.subtitles
        };
        self.save_settings();
        let has = self.current().is_some_and(|c| c.has_sub);
        let body = if on && !has { "Este canal no tiene subtítulos." } else { "" };
        self.toast(if on { "Subtítulos activados" } else { "Subtítulos desactivados" }, body, None);
        self.retune();
    }

    fn toggle_fullscreen(&self) {
        if self.window.is_fullscreen() {
            self.window.unfullscreen();
        } else {
            self.window.fullscreen();
        }
    }

    // --- Capas: menú, ajustes, PIN, confirmar, ayuda ------------------------

    fn layer_widget(&self, layer: Layer) -> Option<gtk::Widget> {
        let ui = &self.ui;
        Some(match layer {
            Layer::None => return None,
            Layer::Guide => ui.guide.root.clone().upcast(),
            Layer::Menu => ui.menu.root.clone().upcast(),
            Layer::Settings => ui.settings.root.clone().upcast(),
            Layer::Pin => ui.pin.root.clone().upcast(),
            Layer::Confirm => ui.confirm.root.clone().upcast(),
            Layer::Help => ui.help.clone().upcast(),
        })
    }

    pub fn open_layer(&self, layer: Layer) {
        self.close_layer();
        self.st.borrow_mut().layer = layer;
        if let Some(w) = self.layer_widget(layer) {
            w.set_visible(true);
        }
    }

    pub fn close_layer(&self) {
        let layer = std::mem::take(&mut self.st.borrow_mut().layer);
        if let Some(w) = self.layer_widget(layer) {
            w.set_visible(false);
        }
    }

    fn menu_row(&self, key: &str, name: &str, extra: &str, selected: bool, action_icon: Option<&str>) -> gtk::Box {
        let row = ui::hbox(&["menu-row"]);
        if selected {
            row.add_css_class("selected");
        }
        if let Some(icon) = action_icon {
            row.add_css_class("action");
            let i = ui::icon(icon);
            i.add_css_class("menu-key");
            row.append(&i);
        } else {
            row.append(&ui::label(key, &["menu-key"]));
        }
        let n = ui::line(&[]);
        n.set_text(name);
        row.append(&n);
        if !extra.is_empty() {
            row.append(&ui::label(extra, &["menu-current"]));
        }
        row
    }

    // Menú de categorías (c): Todos, Favoritos y acciones.
    const MENU_ITEMS: usize = 4;

    fn open_menu(&self) {
        let category = self.st.borrow().category;
        self.st.borrow_mut().menu_index = category;
        self.render_menu();
        self.open_layer(Layer::Menu);
    }

    fn render_menu(&self) {
        let (index, category, total) = {
            let st = self.st.borrow();
            (st.menu_index, st.category, st.channels.len())
        };
        let favs = self.settings.borrow().favorites.len();
        let m = &self.ui.menu;
        while let Some(c) = m.list.first_child() {
            m.list.remove(&c);
        }
        let current = |k| if category == k { "Actual" } else { "" };
        m.list.append(&self.menu_row("1", &format!("Todos los canales · {total}"), current(0), index == 0, None));
        m.list.append(&self.menu_row("2", &format!("Favoritos · {favs}"), current(1), index == 1, None));
        m.list.append(&self.menu_row("", "Ajustes", "", index == 2, Some("emblem-system-symbolic")));
        m.list.append(&self.menu_row("", "Cerrar sesión", "", index == 3, Some("system-log-out-symbolic")));
        set_keys(&m.keys, &[(&["↑", "↓"], "elegir"), (&["Enter"], "ver"), (&["Esc"], "cerrar")]);
    }

    fn pick_category(self: &Rc<Self>, k: usize) {
        if k == 1 && self.settings.borrow().favorites.is_empty() {
            self.close_layer();
            self.toast("Aún no tienes favoritos", "Agrega el canal que estás viendo con *.", None);
            return;
        }
        self.st.borrow_mut().category = k;
        self.close_layer();
        let current = self.st.borrow().current;
        let list = self.category_channels();
        if !list.iter().any(|c| Some(c.id) == current) {
            if let Some(first) = list.first() {
                self.tune(first.id, Mode::Live);
                return;
            }
        }
        self.show_banner();
    }

    fn menu_key(self: &Rc<Self>, key: gdk::Key, ch: Option<char>) {
        let n = Self::MENU_ITEMS;
        let index = self.st.borrow().menu_index;
        match (key, ch) {
            (gdk::Key::Up, _) | (_, Some('k')) => self.st.borrow_mut().menu_index = (index + n - 1) % n,
            (gdk::Key::Down, _) | (_, Some('j')) => self.st.borrow_mut().menu_index = (index + 1) % n,
            (gdk::Key::Return | gdk::Key::KP_Enter, _) | (_, Some(' ')) => {
                match index {
                    0 | 1 => self.pick_category(index),
                    2 => self.open_settings(),
                    _ => self.ask_logout(),
                }
                return;
            }
            (_, Some('1')) => return self.pick_category(0),
            (_, Some('2')) => return self.pick_category(1),
            (_, Some('o')) => return self.open_settings(),
            (gdk::Key::Escape, _) | (_, Some('c')) => return self.close_layer(),
            _ => return,
        }
        self.render_menu();
    }

    // Ajustes (o).
    const SETTINGS_ITEMS: usize = 6;

    fn open_settings(&self) {
        self.st.borrow_mut().settings_index = 0;
        self.render_settings();
        self.open_layer(Layer::Settings);
    }

    fn render_settings(&self) {
        let index = self.st.borrow().settings_index;
        let s = self.settings.borrow().clone();
        let m = &self.ui.settings;
        while let Some(c) = m.list.first_child() {
            m.list.remove(&c);
        }
        let quality = QUALITIES.iter().find(|(k, _)| *k == s.quality).map(|(_, v)| *v).unwrap_or("Automática");
        let items: [(&str, &str, Option<bool>, &str); 6] = [
            ("Calidad de video", "Automática se adapta a tu conexión; Baja usa menos datos", None, quality),
            ("Subtítulos", "En los canales que los tienen", Some(s.subtitles), ""),
            ("Baja latencia", "Menos retraso respecto de la transmisión; con mala conexión se corta más", Some(s.low_latency), ""),
            ("HEVC (H.265)", "Misma calidad con menos datos, si el equipo lo decodifica", Some(s.hevc), ""),
            ("Reloj de 24 horas", "Muestra los horarios como 18:30 en vez de 6:30 p. m.", Some(s.clock24), ""),
            ("Cerrar sesión", "Desvincula este equipo de tu cuenta", None, ""),
        ];
        for (k, (title, description, switch, value)) in items.iter().enumerate() {
            let row = ui::hbox(&["menu-row", "setup-row"]);
            if k == index {
                row.add_css_class("selected");
            }
            let text = ui::vbox(&[]);
            text.set_hexpand(true);
            text.set_valign(gtk::Align::Center);
            text.append(&ui::label(title, &[]));
            text.append(&ui::label(description, &["setup-description"]));
            row.append(&text);
            if let Some(on) = switch {
                let sw = ui::hbox(&["switch"]);
                sw.set_valign(gtk::Align::Center);
                let knob = ui::vbox(&["switch-knob"]);
                knob.set_halign(if *on { gtk::Align::End } else { gtk::Align::Start });
                knob.set_hexpand(true);
                sw.append(&knob);
                if *on {
                    sw.add_css_class("on");
                }
                row.append(&sw);
            } else if !value.is_empty() {
                let v = ui::label(&format!("‹  {value}  ›"), &["setup-value"]);
                v.set_valign(gtk::Align::Center);
                row.append(&v);
            }
            m.list.append(&row);
        }
        set_keys(&m.keys, &[(&["↑", "↓"], "elegir"), (&["Enter"], "cambiar"), (&["Esc"], "cerrar")]);
    }

    fn settings_key(self: &Rc<Self>, key: gdk::Key, ch: Option<char>) {
        let n = Self::SETTINGS_ITEMS;
        let index = self.st.borrow().settings_index;
        match (key, ch) {
            (gdk::Key::Up, _) | (_, Some('k')) => self.st.borrow_mut().settings_index = (index + n - 1) % n,
            (gdk::Key::Down, _) | (_, Some('j')) => self.st.borrow_mut().settings_index = (index + 1) % n,
            (gdk::Key::Left | gdk::Key::Right | gdk::Key::Return | gdk::Key::KP_Enter, _) | (_, Some(' ')) => {
                let back = key == gdk::Key::Left;
                let reload = {
                    let mut s = self.settings.borrow_mut();
                    match index {
                        0 => {
                            let i = QUALITIES.iter().position(|(k, _)| *k == s.quality).unwrap_or(0);
                            let next = if back { (i + QUALITIES.len() - 1) % QUALITIES.len() } else { (i + 1) % QUALITIES.len() };
                            s.quality = QUALITIES[next].0.to_string();
                            Some(true)
                        }
                        1 => {
                            s.subtitles = !s.subtitles;
                            Some(false)
                        }
                        2 => {
                            s.low_latency = !s.low_latency;
                            Some(true)
                        }
                        3 => {
                            s.hevc = !s.hevc;
                            Some(true)
                        }
                        4 => {
                            s.clock24 = !s.clock24;
                            None
                        }
                        _ => {
                            drop(s);
                            return self.ask_logout();
                        }
                    }
                };
                self.save_settings();
                match reload {
                    Some(true) => self.reload_channels(),
                    Some(false) => self.retune(),
                    None => {}
                }
            }
            (gdk::Key::Escape, _) | (_, Some('o')) => return self.close_layer(),
            _ => return,
        }
        self.render_settings();
    }

    fn ask_logout(&self) {
        let c = &self.ui.confirm;
        c.title.set_text("¿Cerrar sesión?");
        c.body.set_text("Este equipo se desvincula de tu cuenta. Para volver a ver tendrás que ingresar un código nuevo.");
        c.ok.set_text("Cerrar sesión");
        self.open_layer(Layer::Confirm);
    }

    // PIN parental.
    fn open_pin(&self, id: i64, mode: Mode) {
        let name = self.channel(id).map(|c| c.name).unwrap_or_default();
        {
            let mut st = self.st.borrow_mut();
            st.pin.clear();
            st.pin_target = Some((id, mode));
        }
        self.ui.pin.body.set_text(&format!("{name} tiene control parental. Ingresa el PIN de tu cuenta para verlo."));
        self.ui.pin.error.set_text("");
        self.render_pin();
        self.open_layer(Layer::Pin);
    }

    fn render_pin(&self) {
        let n = self.st.borrow().pin.len();
        for (k, b) in self.ui.pin.boxes.iter().enumerate() {
            b.set_text(if k < n { "•" } else { "" });
            if k < n {
                b.add_css_class("filled");
            } else {
                b.remove_css_class("filled");
            }
        }
    }

    fn pin_key(self: &Rc<Self>, key: gdk::Key, ch: Option<char>) {
        match (key, ch) {
            (gdk::Key::Escape, _) => {
                self.st.borrow_mut().pin_target = None;
                self.close_layer();
            }
            (gdk::Key::BackSpace, _) => {
                self.st.borrow_mut().pin.pop();
                self.render_pin();
            }
            (_, Some(d)) if d.is_ascii_digit() => {
                let pin = {
                    let mut st = self.st.borrow_mut();
                    if st.pin.len() >= 4 {
                        return;
                    }
                    st.pin.push(d);
                    st.pin.clone()
                };
                self.ui.pin.error.set_text("");
                self.render_pin();
                if pin.len() == 4 {
                    self.check_pin(pin);
                }
            }
            _ => {}
        }
    }

    fn check_pin(self: &Rc<Self>, pin: String) {
        let api = self.api.clone();
        let app = self.clone();
        self.ui.pin.error.set_text("Verificando…");
        glib::spawn_future_local(async move {
            let ok = blocking(move || api.check_pin(&pin)).await;
            let target = app.st.borrow().pin_target.clone();
            let Some((id, mode)) = target else { return };
            match ok {
                Ok(true) => {
                    app.st.borrow_mut().unlocked.insert(id);
                    app.st.borrow_mut().pin_target = None;
                    app.close_layer();
                    app.tune(id, mode);
                }
                Ok(false) => {
                    app.st.borrow_mut().pin.clear();
                    app.render_pin();
                    app.ui.pin.error.set_text("PIN incorrecto. Inténtalo de nuevo.");
                }
                Err(e) => {
                    app.st.borrow_mut().pin.clear();
                    app.render_pin();
                    app.ui.pin.error.set_text(&e);
                }
            }
        });
    }

    // --- Teclado ------------------------------------------------------------

    fn on_key(self: &Rc<Self>, key: gdk::Key, state: gdk::ModifierType) -> bool {
        if state.intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK) {
            return false;
        }
        let ch = key.to_unicode();
        if key == gdk::Key::F11 || ch == Some('f') {
            self.toggle_fullscreen();
            return true;
        }
        let screen = match self.st.borrow().screen {
            Some(Screen::Watch) => None,
            Some(Screen::Failed) => Some(true),
            _ => Some(false),
        };
        if let Some(failed) = screen {
            let current = self.st.borrow().screen;
            let activate = current == Some(Screen::Activate);
            let offer = current == Some(Screen::Offer);
            match (key, ch) {
                (gdk::Key::Return | gdk::Key::KP_Enter, _) if failed => self.start(),
                (gdk::Key::Return | gdk::Key::KP_Enter, _) if offer => self.answer_offer(true),
                (gdk::Key::Escape, _) | (_, Some('n')) if offer => self.answer_offer(false),
                (_, Some('w')) if activate => self.web_login(),
                (gdk::Key::Escape, _) | (_, Some('q')) => self.window.close(),
                _ => return false,
            }
            return true;
        }

        let layer = self.st.borrow().layer;
        match layer {
            Layer::Guide => return self.guide_key(key, ch),
            Layer::Menu => {
                self.menu_key(key, ch);
                return true;
            }
            Layer::Settings => {
                self.settings_key(key, ch);
                return true;
            }
            Layer::Pin => {
                self.pin_key(key, ch);
                return true;
            }
            Layer::Confirm => {
                self.close_layer();
                if matches!(key, gdk::Key::Return | gdk::Key::KP_Enter) {
                    self.logout();
                }
                return true;
            }
            Layer::Help => {
                self.close_layer();
                if key == gdk::Key::Escape || ch == Some('?') {
                    return true;
                }
            }
            Layer::None => {}
        }

        let typing = !self.st.borrow().digits.is_empty();
        match (key, ch) {
            (_, Some(d)) if d.is_ascii_digit() => self.type_digit(d),
            (gdk::Key::Return | gdk::Key::KP_Enter, _) if typing => self.commit_digits(),
            (gdk::Key::Return | gdk::Key::KP_Enter, _) => {
                let target = self.st.borrow().toast_target;
                if let Some(id) = target {
                    self.hide_toast();
                    self.tune(id, Mode::Live);
                } else if self.ui.banner.revealer.reveals_child() {
                    self.hide_banner();
                } else {
                    self.show_banner();
                }
            }
            (gdk::Key::Up | gdk::Key::Page_Up | gdk::Key::KP_Up, _) | (_, Some('k')) => self.step_channel(1),
            (gdk::Key::Down | gdk::Key::Page_Down | gdk::Key::KP_Down, _) | (_, Some('j')) => self.step_channel(-1),
            (gdk::Key::Left, _) | (_, Some('h')) => self.seek(-SEEK_S),
            (gdk::Key::Right, _) | (_, Some('l')) => self.seek(SEEK_S),
            (gdk::Key::BackSpace, _) => {
                let previous = self.st.borrow().previous;
                if let Some(id) = previous {
                    self.tune(id, Mode::Live);
                }
            }
            (_, Some('i')) => self.show_banner(),
            (_, Some(' ')) | (_, Some('p')) => self.toggle_pause(),
            (_, Some('r')) => self.from_start(),
            (_, Some('e')) => self.back_to_live(),
            (_, Some('g')) => self.open_guide(),
            (_, Some('c')) => self.open_menu(),
            (_, Some('o')) => self.open_settings(),
            (_, Some('*')) | (_, Some('F')) => self.toggle_favorite(),
            (_, Some('s')) => self.toggle_subtitles(),
            (_, Some('m')) => self.toggle_mute(),
            (_, Some('+')) | (_, Some('=')) => self.change_volume(VOLUME_STEP),
            (_, Some('-')) => self.change_volume(-VOLUME_STEP),
            (_, Some('?')) => self.open_layer(Layer::Help),
            (gdk::Key::Escape, _) => {
                if typing {
                    self.cancel(Timer::Digits);
                    self.st.borrow_mut().digits.clear();
                    self.ui.digits.set_reveal_child(false);
                } else if self.ui.toast.revealer.reveals_child() {
                    self.hide_toast();
                } else if self.ui.banner.revealer.reveals_child() {
                    self.hide_banner();
                } else {
                    self.window.close();
                }
            }
            (_, Some('q')) => self.window.close(),
            _ => return false,
        }
        true
    }
}

/// Reemplaza la fila de teclas de un diálogo.
pub fn set_keys(row: &gtk::Box, items: &[(&[&str], &str)]) {
    while let Some(c) = row.first_child() {
        row.remove(&c);
    }
    row.append(&ui::keys_row(items));
}

/// "1:05:30" o "12:34".
pub fn duration_text(secs: i64) -> String {
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// Junta programación nueva con la que ya había: reemplaza los programas que
/// empiezan a la misma hora y quita los que se superponen con uno nuevo.
pub fn merge_shows(dst: &mut Vec<Show>, src: Vec<Show>) {
    for s in src {
        dst.retain(|e| e.start == s.start || e.end <= s.start || e.start >= s.end);
        match dst.iter_mut().find(|e| e.start == s.start) {
            Some(e) => *e = s,
            None => dst.push(s),
        }
    }
    dst.sort_by_key(|s| s.start);
    let old = now() - 3 * 24 * 3600;
    dst.retain(|s| s.end > old);
}

fn qr_texture(text: &str) -> Option<gdk::Texture> {
    let code = qrcode::QrCode::new(text.as_bytes()).ok()?;
    let width = code.width();
    let module = 16;
    let size = width * module;
    let mut pixels = vec![255u8; size * size * 3];
    for (i, color) in code.to_colors().iter().enumerate() {
        if *color != qrcode::Color::Dark {
            continue;
        }
        let (x0, y0) = ((i % width) * module, (i / width) * module);
        for y in y0..y0 + module {
            let row = y * size * 3;
            pixels[row + x0 * 3..row + (x0 + module) * 3].fill(0x08);
        }
    }
    let bytes = glib::Bytes::from_owned(pixels);
    Some(gdk::MemoryTexture::new(size as i32, size as i32, gdk::MemoryFormat::R8g8b8, &bytes, size * 3).upcast())
}
