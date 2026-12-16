//! Árbol de widgets. Aquí solo se construyen; app.rs y guide.rs los llenan.
//!
//! ```text
//! window
//! └ root (Overlay)
//!   ├ stack: splash | activate | watch
//!   │   watch (Overlay): video + estado, bloqueo, modo, número, aviso,
//!   │                    volumen y banner de canal
//!   └ capas: guía, menú, ajustes, PIN, confirmar, ayuda
//! ```

use gtk::prelude::*;

pub fn label(text: &str, classes: &[&str]) -> gtk::Label {
    let l = gtk::Label::new(Some(text));
    l.set_css_classes(classes);
    l.set_xalign(0.0);
    l
}

/// Label de una línea que se corta con "…" en vez de ensanchar su contenedor.
pub fn line(classes: &[&str]) -> gtk::Label {
    let l = label("", classes);
    l.set_ellipsize(gtk::pango::EllipsizeMode::End);
    l.set_single_line_mode(true);
    l.set_width_chars(1);
    l.set_hexpand(true);
    l
}

pub fn hbox(classes: &[&str]) -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    b.set_css_classes(classes);
    b
}

pub fn vbox(classes: &[&str]) -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Vertical, 0);
    b.set_css_classes(classes);
    b
}

pub fn icon(name: &str) -> gtk::Image {
    gtk::Image::from_icon_name(name)
}

pub fn kbd(key: &str) -> gtk::Label {
    let l = label(key, &["kbd"]);
    l.set_xalign(0.5);
    l
}

/// "↑ ↓ elegir · Enter ver · Esc cerrar" con las teclas como <kbd>.
pub fn keys_row(items: &[(&[&str], &str)]) -> gtk::Box {
    let row = hbox(&["keys-row"]);
    for (k, (keys, text)) in items.iter().enumerate() {
        if k > 0 {
            row.append(&label("·", &[]));
        }
        for key in *keys {
            row.append(&kbd(key));
        }
        row.append(&label(text, &[]));
    }
    row
}

/// Recuadro de tamaño fijo (por CSS) con una imagen encima. La imagen va como
/// capa del Overlay: así su tamaño natural no agranda el recuadro.
pub fn frame(class: &str, picture_class: &str, fit: gtk::ContentFit) -> (gtk::Overlay, gtk::Picture) {
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&vbox(&[])));
    overlay.set_overflow(gtk::Overflow::Hidden);
    overlay.set_halign(gtk::Align::Start);
    overlay.set_valign(gtk::Align::Center);
    overlay.add_css_class(class);
    let picture = gtk::Picture::new();
    picture.set_content_fit(fit);
    picture.set_can_shrink(true);
    picture.add_css_class(picture_class);
    overlay.add_overlay(&picture);
    overlay.set_clip_overlay(&picture, true);
    (overlay, picture)
}

fn revealer(child: &impl IsA<gtk::Widget>, halign: gtk::Align, valign: gtk::Align) -> gtk::Revealer {
    let r = gtk::Revealer::new();
    r.set_transition_type(gtk::RevealerTransitionType::Crossfade);
    r.set_transition_duration(200);
    r.set_child(Some(child));
    r.set_halign(halign);
    r.set_valign(valign);
    r.set_can_target(false);
    r
}

/// Diálogo centrado sobre un scrim.
fn dialog() -> (gtk::Box, gtk::Box) {
    let scrim = vbox(&["scrim"]);
    let d = vbox(&["dialog"]);
    d.set_halign(gtk::Align::Center);
    d.set_valign(gtk::Align::Center);
    d.set_vexpand(true);
    scrim.append(&d);
    scrim.set_visible(false);
    (scrim, d)
}

pub struct Banner {
    pub revealer: gtk::Revealer,
    pub logo: gtk::Picture,
    pub category: gtk::Label,
    pub number: gtk::Label,
    pub mute: gtk::Label,
    pub mode: gtk::Label,
    pub hd: gtk::Label,
    pub cc: gtk::Label,
    pub star: gtk::Label,
    pub name: gtk::Label,
    pub title: gtk::Label,
    pub episode: gtk::Label,
    pub meta: gtk::Box,
    pub time: gtk::Label,
    pub progress: gtk::ProgressBar,
    pub left: gtk::Label,
    pub next: gtk::Label,
}

pub struct Volume {
    pub revealer: gtk::Revealer,
    pub root: gtk::Box,
    pub icon: gtk::Image,
    pub label: gtk::Label,
    pub progress: gtk::ProgressBar,
    pub value: gtk::Label,
}

pub struct Toast {
    pub revealer: gtk::Revealer,
    pub title: gtk::Label,
    pub body: gtk::Label,
    pub hint: gtk::Label,
}

pub struct Guide {
    pub root: gtk::Box,
    pub badge: gtk::Label,
    pub channel: gtk::Label,
    pub title: gtk::Label,
    pub time: gtk::Label,
    pub episode: gtk::Label,
    pub description: gtk::Label,
    pub clock: gtk::Label,
    pub art: gtk::Picture,
    pub art_logo: gtk::Picture,
    pub ruler: gtk::Fixed,
    pub rows: gtk::Box,
    pub now: gtk::Box,
    pub keys: gtk::Box,
}

pub struct Menu {
    pub root: gtk::Box,
    pub list: gtk::Box,
    pub keys: gtk::Box,
}

pub struct Pin {
    pub root: gtk::Box,
    pub body: gtk::Label,
    pub boxes: Vec<gtk::Label>,
    pub error: gtk::Label,
}

pub struct Confirm {
    pub root: gtk::Box,
    pub title: gtk::Label,
    pub body: gtk::Label,
    pub ok: gtk::Label,
}

pub struct Ui {
    pub root: gtk::Overlay,
    pub stack: gtk::Stack,
    pub splash_status: gtk::Label,
    pub splash_spinner: adw::Spinner,
    pub splash_hint: gtk::Label,
    pub code: Vec<gtk::Label>,
    pub qr: gtk::Picture,
    pub activate_status: gtk::Label,
    pub activate_error: gtk::Label,
    pub offer_source: gtk::Label,
    pub offer_accept: gtk::Box,
    pub offer_other: gtk::Box,
    pub watch: gtk::Overlay,
    pub status: gtk::Box,
    pub status_spinner: adw::Spinner,
    pub status_label: gtk::Label,
    pub lock: gtk::Box,
    pub lock_icon: gtk::Image,
    pub lock_title: gtk::Label,
    pub lock_body: gtk::Label,
    pub mode: gtk::Revealer,
    pub mode_badge: gtk::Label,
    pub mode_time: gtk::Label,
    pub digits: gtk::Revealer,
    pub digits_label: gtk::Label,
    pub toast: Toast,
    pub volume: Volume,
    pub banner: Banner,
    pub guide: Guide,
    pub menu: Menu,
    pub settings: Menu,
    pub pin: Pin,
    pub confirm: Confirm,
    pub help: gtk::Box,
}

fn badge(text: &str, kind: &str) -> gtk::Label {
    let l = label(text, &["badge", kind]);
    l.set_xalign(0.5);
    l.set_valign(gtk::Align::Center);
    l
}

fn splash() -> (gtk::Box, gtk::Label, adw::Spinner, gtk::Label) {
    let page = vbox(&["splash"]);
    let center = vbox(&["splash-box"]);
    center.set_halign(gtk::Align::Center);
    center.set_valign(gtk::Align::Center);
    center.set_vexpand(true);
    let brand = gtk::Label::new(None);
    brand.set_markup("zapping<span foreground=\"#C2F02E\">.</span>");
    brand.add_css_class("brand");
    let spinner = adw::Spinner::new();
    spinner.add_css_class("spinner");
    spinner.set_halign(gtk::Align::Center);
    let status = label("Conectando…", &["splash-status"]);
    status.set_xalign(0.5);
    let hint = label("", &["splash-hint"]);
    hint.set_xalign(0.5);
    center.append(&brand);
    center.append(&spinner);
    center.append(&status);
    center.append(&hint);
    page.append(&center);
    (page, status, spinner, hint)
}

fn activate() -> (gtk::Box, Vec<gtk::Label>, gtk::Picture, gtk::Label, gtk::Label) {
    let page = vbox(&["activate"]);
    let content = hbox(&["activate-box"]);
    content.set_halign(gtk::Align::Center);
    content.set_valign(gtk::Align::Center);
    content.set_vexpand(true);

    let text = vbox(&["activate-text"]);
    text.set_valign(gtk::Align::Center);
    let brand = gtk::Label::new(None);
    brand.set_markup("zapping<span foreground=\"#C2F02E\">.</span>");
    brand.set_css_classes(&["activate-brand"]);
    brand.set_xalign(0.0);
    text.append(&brand);
    text.append(&label("Vincula este equipo", &["h1"]));
    let lead = gtk::Label::new(None);
    lead.set_markup(&format!(
        "En tu celular o computador entra a <span font_family=\"JetBrains Mono\" foreground=\"#C2F02E\">zapping.com/smart</span>\ne ingresa este código:"
    ));
    lead.set_css_classes(&["lead"]);
    lead.set_xalign(0.0);
    text.append(&lead);
    let code = hbox(&["code"]);
    let digits: Vec<gtk::Label> = (0..5)
        .map(|_| {
            let d = label("·", &["code-digit"]);
            d.set_xalign(0.5);
            code.append(&d);
            d
        })
        .collect();
    text.append(&code);
    let status = label("Pidiendo un código…", &["activate-status"]);
    text.append(&status);
    let error = label("", &["activate-error"]);
    text.append(&error);
    let other = label("¿Prefieres otra forma?", &["activate-alt"]);
    text.append(&other);
    text.append(&keys_row(&[(&["w"], "iniciar sesión con correo y clave"), (&["q"], "salir")]));

    let qr_box = vbox(&["qr-box"]);
    qr_box.set_valign(gtk::Align::Center);
    let (plate, qr) = frame("qr-plate", "qr-picture", gtk::ContentFit::Contain);
    qr_box.append(&plate);
    let caption = label("O escanea el código con la cámara de tu celular", &["caption"]);
    caption.set_xalign(0.5);
    caption.set_wrap(true);
    caption.set_max_width_chars(28);
    qr_box.append(&caption);

    content.append(&text);
    content.append(&qr_box);
    page.append(&content);
    (page, digits, qr, status, error)
}

fn banner() -> Banner {
    let root = hbox(&["glass", "banner"]);
    let (frame, logo) = frame("logo-frame", "logo-picture", gtk::ContentFit::Contain);
    root.append(&frame);

    let channel = vbox(&["banner-channel"]);
    channel.set_valign(gtk::Align::Center);
    let category = label("", &["banner-category"]);
    let row = hbox(&["banner-row"]);
    let number = label("", &["number"]);
    let mode = badge("En vivo", "badge-live");
    let mute = badge("Mute", "badge-glass");
    let hd = badge("HD", "badge-outline");
    let cc = badge("CC", "badge-outline");
    let star = badge("★", "badge-outline");
    star.add_css_class("star");
    for w in [&number, &mode, &hd, &cc, &star, &mute] {
        row.append(w);
    }
    let name = line(&["channel-name"]);
    name.set_hexpand(false);
    name.set_max_width_chars(18);
    channel.append(&category);
    channel.append(&row);
    channel.append(&name);
    root.append(&channel);

    let program = vbox(&["banner-program"]);
    program.set_hexpand(true);
    program.set_valign(gtk::Align::Center);
    let title = line(&["program-title"]);
    let episode = line(&["program-episode"]);
    let meta = hbox(&["program-meta"]);
    let time = label("", &[]);
    let progress = gtk::ProgressBar::new();
    progress.set_hexpand(true);
    progress.set_valign(gtk::Align::Center);
    let left = label("", &["program-left"]);
    meta.append(&time);
    meta.append(&progress);
    meta.append(&left);
    let next = line(&["program-next"]);
    program.append(&title);
    program.append(&episode);
    program.append(&meta);
    program.append(&next);
    root.append(&program);

    let revealer = revealer(&root, gtk::Align::Fill, gtk::Align::End);
    Banner { revealer, logo, category, number, mute, mode, hd, cc, star, name, title, episode, meta, time, progress, left, next }
}

fn volume() -> Volume {
    let root = hbox(&["glass", "volume"]);
    let icon = icon("audio-volume-high-symbolic");
    let label = label("Volumen", &["volume-label"]);
    let progress = gtk::ProgressBar::new();
    progress.set_hexpand(true);
    progress.set_valign(gtk::Align::Center);
    let value = self::label("100", &["volume-value"]);
    value.set_xalign(1.0);
    root.append(&icon);
    root.append(&label);
    root.append(&progress);
    root.append(&value);
    let revealer = revealer(&root, gtk::Align::Center, gtk::Align::End);
    Volume { revealer, root, icon, label, progress, value }
}

fn toast() -> Toast {
    let root = vbox(&["glass", "toast"]);
    let title = line(&["toast-title"]);
    let body = label("", &["toast-body"]);
    body.set_wrap(true);
    body.set_max_width_chars(60);
    let hint = label("", &["toast-hint"]);
    root.append(&title);
    root.append(&body);
    root.append(&hint);
    Toast { revealer: revealer(&root, gtk::Align::Center, gtk::Align::Start), title, body, hint }
}

fn guide() -> Guide {
    let root = vbox(&["guide"]);
    let header = hbox(&["guide-header"]);
    let info = vbox(&["guide-info"]);
    info.set_hexpand(true);
    let meta = hbox(&["guide-meta"]);
    let badge = badge("", "badge-live");
    let channel = label("", &["guide-channel"]);
    meta.append(&badge);
    meta.append(&channel);
    let title = line(&["guide-title"]);
    let time = label("", &["guide-time"]);
    let episode = line(&["guide-episode"]);
    let description = label("", &["guide-description"]);
    description.set_wrap(true);
    description.set_lines(3);
    description.set_ellipsize(gtk::pango::EllipsizeMode::End);
    description.set_max_width_chars(80);
    description.set_valign(gtk::Align::Start);
    for w in [meta.upcast_ref::<gtk::Widget>(), title.upcast_ref(), time.upcast_ref(), episode.upcast_ref(), description.upcast_ref()] {
        info.append(w);
    }
    let side = vbox(&["guide-side"]);
    let clock = label("", &["guide-clock"]);
    clock.set_halign(gtk::Align::End);
    let art_overlay = gtk::Overlay::new();
    let (art_frame, art) = frame("guide-art", "guide-art-picture", gtk::ContentFit::Cover);
    let art_logo = gtk::Picture::new();
    art_logo.set_can_shrink(true);
    art_logo.set_content_fit(gtk::ContentFit::Contain);
    art_logo.add_css_class("guide-art-logo");
    art_overlay.set_child(Some(&art_frame));
    art_overlay.add_overlay(&art_logo);
    art_overlay.set_clip_overlay(&art_logo, true);
    side.append(&clock);
    side.append(&art_overlay);
    header.append(&info);
    header.append(&side);

    let grid = gtk::Overlay::new();
    grid.add_css_class("guide-grid");
    grid.set_vexpand(true);
    grid.set_overflow(gtk::Overflow::Hidden);
    let content = vbox(&[]);
    let ruler = gtk::Fixed::new();
    ruler.add_css_class("guide-ruler");
    let rows = vbox(&["guide-rows"]);
    content.append(&ruler);
    content.append(&rows);
    grid.set_child(Some(&content));
    let now = vbox(&["guide-now"]);
    now.set_halign(gtk::Align::Start);
    now.set_valign(gtk::Align::Fill);
    now.set_can_target(false);
    grid.add_overlay(&now);

    let keys = hbox(&["guide-keys"]);
    root.append(&header);
    root.append(&grid);
    root.append(&keys);
    root.set_hexpand(true);
    root.set_vexpand(true);
    root.set_visible(false);
    Guide { root, badge, channel, title, time, episode, description, clock, art, art_logo, ruler, rows, now, keys }
}

fn menu(title: &str) -> Menu {
    let (root, d) = dialog();
    let title = label(title, &["dialog-title"]);
    let list = vbox(&["menu-list"]);
    let keys = hbox(&[]);
    d.append(&title);
    d.append(&list);
    d.append(&keys);
    Menu { root, list, keys }
}

fn pin() -> Pin {
    let (root, d) = dialog();
    let i = icon("system-lock-screen-symbolic");
    i.add_css_class("dialog-icon");
    i.set_halign(gtk::Align::Start);
    d.append(&i);
    d.append(&label("Control parental", &["dialog-title"]));
    let body = label("", &["dialog-body"]);
    body.set_wrap(true);
    body.set_max_width_chars(48);
    d.append(&body);
    let row = hbox(&["pin"]);
    let boxes: Vec<gtk::Label> = (0..4)
        .map(|_| {
            let b = label("", &["pin-box"]);
            b.set_xalign(0.5);
            row.append(&b);
            b
        })
        .collect();
    d.append(&row);
    let error = label("", &["pin-error"]);
    d.append(&error);
    d.append(&keys_row(&[(&["0–9"], "PIN"), (&["⌫"], "borrar"), (&["Esc"], "cancelar")]));
    Pin { root, body, boxes, error }
}

fn confirm() -> Confirm {
    let (root, d) = dialog();
    let i = icon("system-log-out-symbolic");
    i.add_css_class("dialog-icon");
    i.set_halign(gtk::Align::Start);
    let title = label("", &["dialog-title"]);
    let body = label("", &["dialog-body"]);
    body.set_wrap(true);
    body.set_max_width_chars(48);
    let actions = hbox(&["dialog-actions"]);
    let ok_button = hbox(&["button", "button-primary"]);
    ok_button.append(&kbd("Enter"));
    let ok = label("", &[]);
    ok_button.append(&ok);
    let cancel = hbox(&["button", "button-secondary"]);
    cancel.append(&kbd("Esc"));
    cancel.append(&label("Cancelar", &[]));
    for b in [&ok_button, &cancel] {
        b.set_valign(gtk::Align::Center);
        for c in [b.first_child(), b.last_child()].into_iter().flatten() {
            c.set_valign(gtk::Align::Center);
        }
        actions.append(b);
    }
    d.append(&i);
    d.append(&title);
    d.append(&body);
    d.append(&actions);
    Confirm { root, title, body, ok }
}

const HELP: [(&[&str], &str); 16] = [
    (&["↑", "↓"], "cambiar de canal"),
    (&["0–9"], "ir a un canal"),
    (&["⌫"], "canal anterior"),
    (&["i"], "información"),
    (&["g"], "guía"),
    (&["c"], "categorías"),
    (&["*"], "favorito"),
    (&["r"], "desde el inicio"),
    (&["←", "→"], "retroceder/adelantar"),
    (&["Espacio"], "pausa"),
    (&["e"], "volver al vivo"),
    (&["m"], "silenciar"),
    (&["+", "−"], "volumen"),
    (&["s"], "subtítulos"),
    (&["o"], "ajustes"),
    (&["f"], "pantalla completa"),
];

fn help() -> gtk::Box {
    let root = vbox(&["glass", "help"]);
    let grid = gtk::Grid::new();
    grid.set_row_spacing(0);
    for (k, (keys, text)) in HELP.iter().chain([(&["?"][..], "ayuda"), (&["q"][..], "salir")].iter()).enumerate() {
        let item = hbox(&["help-item"]);
        for key in *keys {
            item.append(&kbd(key));
        }
        item.append(&label(text, &[]));
        grid.attach(&item, (k % 6) as i32, (k / 6) as i32, 1, 1);
    }
    grid.add_css_class("help");
    root.append(&grid);
    root.set_halign(gtk::Align::Center);
    root.set_valign(gtk::Align::End);
    root.set_visible(false);
    root
}

/// Oferta de la sesión encontrada en un navegador.
fn offer() -> (gtk::Box, gtk::Label, gtk::Box, gtk::Box) {
    let page = vbox(&["splash"]);
    let center = vbox(&["splash-box"]);
    center.set_halign(gtk::Align::Center);
    center.set_valign(gtk::Align::Center);
    center.set_vexpand(true);
    let brand = gtk::Label::new(None);
    brand.set_markup("zapping<span foreground=\"#C2F02E\">.</span>");
    brand.add_css_class("brand");
    let title = label("¿Usamos tu sesión del navegador?", &["h1"]);
    title.set_xalign(0.5);
    let source = label("", &["splash-status"]);
    source.set_xalign(0.5);
    // Se pueden usar con el teclado o con el mouse.
    let actions = hbox(&["dialog-actions"]);
    actions.set_halign(gtk::Align::Center);
    let accept = hbox(&["button", "button-primary"]);
    accept.append(&kbd("Enter"));
    accept.append(&label("Usar esta sesión", &[]));
    let other = hbox(&["button", "button-secondary"]);
    other.append(&kbd("Esc"));
    other.append(&label("Entrar de otra forma", &[]));
    for b in [&accept, &other] {
        b.set_valign(gtk::Align::Center);
        b.set_cursor_from_name(Some("pointer"));
        let mut child = b.first_child();
        while let Some(c) = child {
            c.set_valign(gtk::Align::Center);
            child = c.next_sibling();
        }
        actions.append(b);
    }
    let keys = keys_row(&[(&["q"], "salir")]);
    keys.set_halign(gtk::Align::Center);
    center.append(&brand);
    center.append(&title);
    center.append(&source);
    center.append(&actions);
    center.append(&keys);
    page.append(&center);
    (page, source, accept, other)
}

pub fn build() -> Ui {
    let root = gtk::Overlay::new();
    let stack = gtk::Stack::new();
    stack.set_transition_type(gtk::StackTransitionType::Crossfade);
    stack.set_transition_duration(300);
    root.set_child(Some(&stack));

    let (splash_page, splash_status, splash_spinner, splash_hint) = splash();
    stack.add_named(&splash_page, Some("splash"));
    let (activate_page, code, qr, activate_status, activate_error) = activate();
    stack.add_named(&activate_page, Some("activate"));
    let (offer_page, offer_source, offer_accept, offer_other) = offer();
    stack.add_named(&offer_page, Some("offer"));

    let watch = gtk::Overlay::new();
    watch.add_css_class("video");
    stack.add_named(&watch, Some("watch"));

    // Cargando / sin señal.
    let status = vbox(&["status"]);
    status.set_halign(gtk::Align::Center);
    status.set_valign(gtk::Align::Center);
    status.set_can_target(false);
    let status_spinner = adw::Spinner::new();
    status_spinner.add_css_class("spinner");
    status_spinner.set_halign(gtk::Align::Center);
    let status_label = label("", &["status-label"]);
    status_label.set_xalign(0.5);
    status.append(&status_spinner);
    status.append(&status_label);
    status.set_visible(false);
    watch.add_overlay(&status);

    // Canal bloqueado (fuera del plan) o sin señal prolongada.
    let lock = vbox(&["glass", "status-card"]);
    lock.set_halign(gtk::Align::Center);
    lock.set_valign(gtk::Align::Center);
    let lock_icon = icon("system-lock-screen-symbolic");
    lock_icon.set_halign(gtk::Align::Start);
    let lock_title = label("", &["status-title"]);
    let lock_body = label("", &["status-body"]);
    lock_body.set_wrap(true);
    lock_body.set_max_width_chars(48);
    lock.append(&lock_icon);
    lock.append(&lock_title);
    lock.append(&lock_body);
    lock.append(&keys_row(&[(&["↑", "↓"], "cambiar de canal"), (&["g"], "guía")]));
    lock.set_visible(false);
    watch.add_overlay(&lock);

    // Modo (desde el inicio, repetición, pausa), arriba a la izquierda.
    let mode_box = hbox(&["glass", "mode"]);
    let mode_badge = badge("", "badge-outline");
    let mode_time = label("", &["mode-time"]);
    mode_time.set_valign(gtk::Align::Center);
    mode_box.append(&mode_badge);
    mode_box.append(&mode_time);
    let mode = revealer(&mode_box, gtk::Align::Start, gtk::Align::Start);
    watch.add_overlay(&mode);

    let digits_label = label("", &["glass", "digits"]);
    let digits = revealer(&digits_label, gtk::Align::End, gtk::Align::Start);
    watch.add_overlay(&digits);

    let toast = toast();
    let volume = volume();
    watch.add_overlay(&volume.revealer);
    let banner = banner();
    watch.add_overlay(&banner.revealer);

    let guide = guide();
    let settings = menu("Ajustes");
    let menu = menu("Categorías");
    let pin = pin();
    let confirm = confirm();
    let help = help();
    root.add_overlay(&guide.root);
    for w in [&menu.root, &settings.root, &pin.root, &confirm.root] {
        root.add_overlay(w);
    }
    root.add_overlay(&help);
    // Los avisos van encima de todo (también de la guía).
    root.add_overlay(&toast.revealer);

    Ui {
        root,
        stack,
        splash_status,
        splash_spinner,
        splash_hint,
        code,
        qr,
        activate_status,
        activate_error,
        offer_source,
        offer_accept,
        offer_other,
        watch,
        status,
        status_spinner,
        status_label,
        lock,
        lock_icon,
        lock_title,
        lock_body,
        mode,
        mode_badge,
        mode_time,
        digits,
        digits_label,
        toast,
        volume,
        banner,
        guide,
        menu,
        settings,
        pin,
        confirm,
        help,
    }
}
