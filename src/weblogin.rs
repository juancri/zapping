//! Inicio de sesión con la página oficial de Zapping (correo y clave, Google o
//! Apple) en una ventana con WebKitGTK. El login de la web exige un reCAPTCHA,
//! que solo se puede resolver en un navegador; por eso no hay formulario
//! nativo. Cuando la página sale del login hacia app.zapping.com, se toman las
//! cookies de la sesión (las de caucau y las de app) y se cierra la ventana; el
//! loginToken se saca después con esas cookies (`Api::web_session`).
//!
//! La sesión del WebView es efímera: no queda nada guardado en disco.

use crate::api;
use adw::prelude::*;
use gtk::glib;
use std::cell::Cell;
use std::rc::Rc;
use webkit6::prelude::*;

/// Si la página ya salió del login: cualquier página de app.zapping.com que no
/// sea /v2/login (el dashboard, el webplayer…).
fn logged_in(uri: &str) -> bool {
    let Some(rest) = uri.strip_prefix("https://app.zapping.com") else { return false };
    let path = rest.split(['?', '#']).next().unwrap_or("");
    !path.is_empty() && path != "/" && !path.starts_with("/v2/login")
}

/// Las cookies que el WebView mandaría a estas páginas.
const COOKIE_URLS: [&str; 2] = ["https://caucau.zapping.com/watch", api::WEBPLAYER_URL];

/// Junta las cookies de `COOKIE_URLS[i..]` en `jar` y llama a `then`.
fn collect(manager: webkit6::CookieManager, i: usize, mut jar: Vec<api::Cookie>, then: Box<dyn FnOnce(Vec<api::Cookie>)>) {
    let Some(url) = COOKIE_URLS.get(i) else { return then(jar) };
    let m = manager.clone();
    manager.cookies(url, gtk::gio::Cancellable::NONE, move |result| {
        for c in result.unwrap_or_default() {
            let mut c = c.clone();
            let (Some(domain), Some(name), Some(value)) = (c.domain(), c.name(), c.value()) else { continue };
            let cookie = api::Cookie { domain: domain.to_string(), name: name.to_string(), value: value.to_string() };
            if !jar.contains(&cookie) {
                jar.push(cookie);
            }
        }
        collect(m, i + 1, jar, then);
    });
}

/// Abre la ventana de login. `done` recibe las cookies de zapping.com y el
/// User-Agent del WebView (la sesión queda ligada a él), o None si se cerró
/// la ventana sin iniciar sesión.
pub fn open(parent: &impl IsA<gtk::Window>, done: impl Fn(Option<(Vec<api::Cookie>, String)>) + 'static) {
    let session = webkit6::NetworkSession::new_ephemeral();
    let view = webkit6::WebView::builder().network_session(&session).build();
    view.set_is_muted(true);
    view.set_vexpand(true);
    view.set_hexpand(true);

    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&adw::WindowTitle::new("Iniciar sesión en Zapping", "app.zapping.com")));
    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(&header);
    content.append(&view);

    let window = adw::Window::builder()
        .title("Iniciar sesión en Zapping")
        .default_width(1000)
        .default_height(780)
        .modal(true)
        .transient_for(parent)
        .content(&content)
        .build();
    window.add_css_class("weblogin");

    let done = Rc::new(done);
    let finished = Rc::new(Cell::new(false));

    {
        let done = done.clone();
        let finished = finished.clone();
        window.connect_close_request(move |_| {
            if !finished.replace(true) {
                done(None);
            }
            glib::Propagation::Proceed
        });
    }

    let weak = window.downgrade();
    view.connect_load_changed(move |view, event| {
        if event != webkit6::LoadEvent::Committed && event != webkit6::LoadEvent::Finished {
            return;
        }
        let uri = view.uri().map(|u| u.to_string()).unwrap_or_default();
        if !logged_in(&uri) || finished.get() {
            return;
        }
        finished.set(true);
        let Some(manager) = session.cookie_manager() else {
            done(None);
            return;
        };
        let done = done.clone();
        let weak = weak.clone();
        let session = session.clone();
        let user_agent = WebViewExt::settings(view).and_then(|s| s.user_agent()).map(|u| u.to_string()).unwrap_or_default();
        collect(
            manager,
            0,
            Vec::new(),
            Box::new(move |jar| {
                // Cerrar la ventana destruye el WebView y su sesión de red: no se
                // puede hacer dentro de un callback del CookieManager (WebKit se
                // cae). Se cierra después, y la sesión se suelta un rato más tarde.
                glib::idle_add_local_once(move || {
                    done((!jar.is_empty()).then_some((jar, user_agent)));
                    if let Some(w) = weak.upgrade() {
                        w.close();
                    }
                    glib::timeout_add_local_once(std::time::Duration::from_secs(5), move || drop(session));
                });
            }),
        );
    });

    view.load_uri(api::WEB_LOGIN_URL);
    window.present();
}
