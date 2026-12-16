//! Guía de programación (g), como la de livetv (GuideScreen/GuideRow/TimeRuler
//! del design system): arriba el detalle del programa elegido; abajo una fila
//! por canal de la categoría con sus programas sobre una línea de tiempo, y la
//! línea roja de ahora.
//!
//! La programación sale de nowplaying (dos programas pasados, el actual y dos
//! siguientes de cada canal); al moverse más allá se piden más con /next y
//! /past. Enter sobre el programa al aire sintoniza el canal; sobre uno ya
//! emitido, si el canal tiene reverse EPG, lo reproduce desde su inicio.

use crate::api::{Channel, Show, ShowInfo};
use crate::app::{blocking, merge_shows, now, set_keys, App, Layer, Mode, Timer};
use crate::ui;
use gtk::prelude::*;
use gtk::{gdk, glib};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// Inicio de la línea de tiempo, en px de diseño (columna del canal + espacio).
const TIMELINE_X: f64 = 308.0;
/// px de diseño por minuto.
const PPM: f64 = 9.5;
const ROWS: usize = 5;
const ROW_H: f64 = 104.0;
const HALF: i64 = 1800;

#[derive(Default)]
pub struct GuideState {
    row: usize,
    /// Momento elegido: ahora, o el inicio del programa elegido. Mantiene la
    /// columna al cambiar de fila.
    time: i64,
    ids: Vec<i64>,
    fetching: HashSet<(String, bool)>,
    info: HashMap<(String, i64), Option<ShowInfo>>,
}

/// Programas de un canal; sin programación, un solo bloque que cubre todo.
fn programs(app: &App, ch: &Channel) -> (Vec<Show>, bool) {
    let list = app.st.borrow().epg.get(&ch.alias).cloned().unwrap_or_default();
    if !list.is_empty() {
        return (list, false);
    }
    let t = now();
    let placeholder = Show {
        start: t - 86400,
        end: t + 86400,
        title: ch.name.clone(),
        image: None,
        episode_title: None,
        season: None,
        episode: None,
        kind: None,
    };
    (vec![placeholder], true)
}

/// Programa al aire en `time`, o el siguiente; el último si no hay más.
fn program_at(list: &[Show], time: i64) -> usize {
    list.iter().position(|p| p.end > time).unwrap_or(list.len().saturating_sub(1))
}

fn replayable(ch: &Channel, p: &Show) -> bool {
    ch.reverse_epg > 0 && p.end <= now() && now() - p.end <= ch.reverse_epg * 3600
}

const WEEKDAYS: [&str; 7] = ["Lunes", "Martes", "Miércoles", "Jueves", "Viernes", "Sábado", "Domingo"];

/// "Hoy", "Mañana", "Ayer" o el día de la semana.
fn day_name(t: i64) -> &'static str {
    let day = |t: i64| glib::DateTime::from_unix_local(t).ok().map(|d| (d.ymd(), d.day_of_week()));
    let (Some((date, weekday)), Some((today, _))) = (day(t), day(now())) else { return "" };
    if date == today {
        "Hoy"
    } else if Some(date) == day(now() + 86400).map(|d| d.0) {
        "Mañana"
    } else if Some(date) == day(now() - 86400).map(|d| d.0) {
        "Ayer"
    } else {
        WEEKDAYS[(weekday as usize).clamp(1, 7) - 1]
    }
}

impl App {
    pub fn open_guide(self: &Rc<Self>) {
        let ids: Vec<i64> = self.category_channels().iter().map(|c| c.id).collect();
        if ids.is_empty() {
            return;
        }
        let current = self.st.borrow().current;
        {
            let mut st = self.st.borrow_mut();
            st.guide.row = ids.iter().position(|&id| Some(id) == current).unwrap_or(0);
            st.guide.ids = ids;
            st.guide.time = now();
        }
        self.open_layer(Layer::Guide);
        self.render_guide();
    }

    fn guide_channel(&self) -> Option<Channel> {
        let id = {
            let st = self.st.borrow();
            *st.guide.ids.get(st.guide.row)?
        };
        self.channel(id)
    }

    fn guide_focused(&self, ch: &Channel) -> (Show, bool) {
        let (list, placeholder) = programs(self, ch);
        let time = self.st.borrow().guide.time.max(if placeholder { now() } else { i64::MIN });
        let k = program_at(&list, time);
        (list[k].clone(), placeholder)
    }

    pub fn render_guide(self: &Rc<Self>) {
        let Some(ch) = self.guide_channel() else { return };
        let g = &self.ui.guide;
        let scale = self.style.scale();
        let t = now();
        let (list, placeholder) = programs(self, &ch);
        let time = self.st.borrow().guide.time;
        let k = program_at(&list, time);
        let focused = list[k].clone();

        // Detalle del programa elegido.
        let airing = focused.start <= t && t < focused.end;
        let past = focused.end <= t;
        let (badge, class) = if placeholder {
            ("", "badge-outline")
        } else if airing {
            ("EN VIVO", "badge-live")
        } else if past && replayable(&ch, &focused) {
            ("REPETICIÓN", "badge-accent")
        } else if past {
            ("YA EMITIDO", "badge-outline")
        } else {
            ("PRÓXIMAMENTE", "badge-outline")
        };
        g.badge.set_text(badge);
        g.badge.set_visible(!badge.is_empty());
        g.badge.set_css_classes(&["badge", class]);
        g.channel.set_text(&format!("{} · {}", ch.name, ch.number));
        g.title.set_text(if placeholder { "Sin programación" } else { &focused.title });
        g.time.set_text(&if placeholder {
            String::new()
        } else {
            let day = day_name(focused.start);
            let prefix = if day == "Hoy" { String::new() } else { format!("{day} · ") };
            format!("{prefix}{} – {}", self.clock(focused.start), self.clock(focused.end))
        });
        let episode = focused.episode_line();
        g.episode.set_visible(episode.is_some());
        g.episode.set_text(episode.as_deref().unwrap_or_default());
        let info = self.st.borrow().guide.info.get(&(ch.alias.clone(), focused.start)).cloned();
        let description = match &info {
            Some(Some(i)) => {
                let mut head: Vec<String> = Vec::new();
                head.extend(focused.kind.clone());
                if !i.genres.is_empty() {
                    head.push(i.genres.clone());
                }
                head.extend(i.year.map(|y| y.to_string()));
                head.extend(i.rating.clone());
                [head.join(" · "), i.description.clone()].iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join("\n")
            }
            _ => focused.kind.clone().unwrap_or_default(),
        };
        g.description.set_text(&description);
        if !placeholder && info.is_none() {
            self.load_info(&ch, &focused);
        }
        g.clock.set_text(&self.clock(t));
        let image = if placeholder { None } else { focused.image_url(640) };
        self.images.show(&g.art, image.as_deref(), false);
        self.images.show(&g.art_logo, if image.is_none() { Some(ch.logo_url()) } else { None }.as_deref(), true);

        // Ventana de tiempo: desde la media hora en curso, corrida si el
        // programa elegido queda antes o más allá de las dos horas.
        let width = self.window.width() as f64 - 96.0 * scale;
        let timeline = (width - TIMELINE_X * scale).max(100.0);
        let span = (timeline / (PPM * scale) * 60.0) as i64;
        let mut start = t.div_euclid(HALF) * HALF;
        if !placeholder && focused.start < start {
            start = focused.start.div_euclid(HALF) * HALF;
        } else if !placeholder && focused.start >= start + 4 * HALF {
            start = focused.start.div_euclid(HALF) * HALF - HALF;
        }
        let x = |at: i64| (at - start) as f64 / 60.0 * PPM * scale;

        while let Some(c) = g.ruler.first_child() {
            g.ruler.remove(&c);
        }
        g.ruler.put(&ui::label(day_name(start.max(focused.start.min(t))), &["guide-ruler-now"]), 20.0 * scale, 10.0 * scale);
        let mut mark = start;
        while x(mark) < timeline - 60.0 * scale {
            g.ruler.put(&ui::label(&self.clock(mark), &["guide-ruler-mark"]), TIMELINE_X * scale + x(mark), 10.0 * scale);
            mark += HALF;
        }
        let now_visible = start <= t && x(t) < timeline;
        g.now.set_visible(now_visible);
        g.now.set_margin_start((TIMELINE_X * scale + x(t)).max(0.0) as i32);

        // Filas: el canal elegido queda en la tercera mientras se pueda.
        while let Some(c) = g.rows.first_child() {
            g.rows.remove(&c);
        }
        let (ids, row) = {
            let st = self.st.borrow();
            (st.guide.ids.clone(), st.guide.row)
        };
        let first = row.saturating_sub(2).min(ids.len().saturating_sub(ROWS));
        for (i, id) in ids.iter().enumerate().skip(first).take(ROWS) {
            let Some(c) = self.channel(*id) else { continue };
            let is_focused = i == row;
            let r = ui::hbox(&["guide-row"]);
            if is_focused {
                r.add_css_class("focused");
            }
            let info = ui::hbox(&["guide-row-channel"]);
            let number = ui::label(&c.number.to_string(), &["guide-row-number"]);
            if self.is_favorite(c.id) {
                number.add_css_class("fav");
            }
            number.set_valign(gtk::Align::Center);
            let (logo_frame, logo) = ui::frame("guide-logo", "guide-logo-picture", gtk::ContentFit::Contain);
            self.images.show(&logo, Some(&c.logo_url()), true);
            let name = ui::line(&["guide-row-name"]);
            name.set_text(&c.name);
            name.set_valign(gtk::Align::Center);
            info.append(&number);
            info.append(&logo_frame);
            info.append(&name);
            info.set_size_request((260.0 * scale) as i32 + (40.0 * scale) as i32, -1);
            info.set_hexpand(false);
            name.set_hexpand(true);

            let line = gtk::Fixed::new();
            line.set_hexpand(true);
            line.set_overflow(gtk::Overflow::Hidden);
            let (row_list, row_placeholder) = if is_focused { (list.clone(), placeholder) } else { programs(self, &c) };
            for (j, p) in row_list.iter().enumerate() {
                let left = x(p.start).max(0.0);
                let right = x(p.end).min(timeline);
                if right - left < 6.0 * scale {
                    continue;
                }
                let block = ui::vbox(&["guide-program"]);
                block.set_valign(gtk::Align::Center);
                let p_airing = p.start <= t && t < p.end && !row_placeholder;
                if p_airing {
                    block.add_css_class("airing");
                }
                if p.end <= t && !row_placeholder {
                    block.add_css_class("past");
                }
                if row_placeholder {
                    block.add_css_class("placeholder");
                }
                if is_focused && j == k {
                    block.add_css_class("focused");
                }
                let title = ui::line(&["guide-program-title"]);
                title.set_text(if row_placeholder { "Sin programación" } else { &p.title });
                let when = ui::hbox(&["guide-program-time"]);
                if p_airing {
                    let dot = ui::vbox(&["guide-program-dot"]);
                    dot.set_valign(gtk::Align::Center);
                    when.append(&dot);
                }
                if !row_placeholder && replayable(&c, p) {
                    when.append(&ui::icon("view-refresh-symbolic"));
                }
                let when_text = if row_placeholder { String::new() } else { format!("{} – {}", self.clock(p.start), self.clock(p.end)) };
                when.append(&ui::label(&when_text, &[]));
                block.append(&title);
                block.append(&when);
                block.set_size_request(((right - left) - 8.0 * scale).max(1.0) as i32, (ROW_H * scale) as i32);
                line.put(&block, left, 0.0);
            }
            r.append(&info);
            r.append(&line);
            g.rows.append(&r);

            // Programación de más si la fila no cubre la ventana.
            if !row_placeholder {
                if let (Some(first), Some(last)) = (row_list.first(), row_list.last()) {
                    if last.end < start + span || (is_focused && k + 1 == row_list.len()) {
                        self.fetch_more(&c, true, last.start);
                    }
                    if first.start > start || (is_focused && k == 0) {
                        self.fetch_more(&c, false, first.start);
                    }
                }
            }
        }

        let enter = if placeholder || airing {
            "ver"
        } else if past && replayable(&ch, &focused) {
            "ver repetición"
        } else {
            ""
        };
        let mut keys: Vec<(&[&str], &str)> = vec![(&["↑", "↓"], "canal"), (&["←", "→"], "programa")];
        if !enter.is_empty() {
            keys.push((&["Enter"], enter));
        }
        if airing && !placeholder && (ch.start_over || ch.reverse_epg > 0) {
            keys.push((&["r"], "desde el inicio"));
        }
        keys.push((&["Esc"], "cerrar"));
        set_keys(&g.keys, &keys);
    }

    /// Pide más programación de un canal (`next`: hacia adelante desde `from`;
    /// si no, hacia atrás).
    fn fetch_more(self: &Rc<Self>, ch: &Channel, next: bool, from: i64) {
        let key = (ch.alias.clone(), next);
        if !self.st.borrow_mut().guide.fetching.insert(key.clone()) {
            return;
        }
        let api = self.api.clone();
        let alias = ch.alias.clone();
        let app = self.clone();
        glib::spawn_future_local(async move {
            let a = alias.clone();
            let result = blocking(move || if next { api.next_shows(&a, from) } else { api.past_shows(&a, from) }).await;
            let added = match result {
                Ok(list) => {
                    let mut st = app.st.borrow_mut();
                    let entry = st.epg.entry(alias).or_default();
                    let before = entry.len();
                    merge_shows(entry, list);
                    entry.len() > before
                }
                Err(e) => {
                    eprintln!("EPG {}: {e}", key.0);
                    false
                }
            };
            // Si no llegó nada nuevo se deja marcado: es el fin de lo disponible.
            if added {
                app.st.borrow_mut().guide.fetching.remove(&key);
                if app.st.borrow().layer == Layer::Guide {
                    app.render_guide();
                }
            }
        });
    }

    /// Descripción del programa elegido, pedida con un poco de espera para no
    /// pedir la de cada programa por el que se pasa.
    fn load_info(self: &Rc<Self>, ch: &Channel, show: &Show) {
        let key = (ch.alias.clone(), show.start);
        self.after(Timer::GuideInfo, 300, move |app| {
            if app.st.borrow().guide.info.contains_key(&key) {
                return;
            }
            app.st.borrow_mut().guide.info.insert(key.clone(), None);
            let api = app.api.clone();
            let app = app.clone();
            glib::spawn_future_local(async move {
                let (alias, start) = key.clone();
                let result = blocking(move || api.show_info(&alias, start)).await;
                app.st.borrow_mut().guide.info.insert(key, result.ok());
                if app.st.borrow().layer == Layer::Guide {
                    app.render_guide();
                }
            });
        });
    }

    pub fn guide_key(self: &Rc<Self>, key: gdk::Key, ch: Option<char>) -> bool {
        let n = self.st.borrow().guide.ids.len();
        let t = now();
        match (key, ch) {
            (gdk::Key::Up, _) | (_, Some('k')) => {
                let mut st = self.st.borrow_mut();
                st.guide.row = (st.guide.row + n - 1) % n;
            }
            (gdk::Key::Down, _) | (_, Some('j')) => {
                let mut st = self.st.borrow_mut();
                st.guide.row = (st.guide.row + 1) % n;
            }
            (gdk::Key::Page_Up, _) => {
                let mut st = self.st.borrow_mut();
                st.guide.row = st.guide.row.saturating_sub(ROWS);
            }
            (gdk::Key::Page_Down, _) => {
                let mut st = self.st.borrow_mut();
                st.guide.row = (st.guide.row + ROWS).min(n - 1);
            }
            (gdk::Key::Left | gdk::Key::Right, _) | (_, Some('h' | 'l')) => {
                let Some(c) = self.guide_channel() else { return true };
                let (list, placeholder) = programs(self, &c);
                if placeholder {
                    return true;
                }
                let time = self.st.borrow().guide.time;
                let k = program_at(&list, time) as i64;
                let back = key == gdk::Key::Left || ch == Some('h');
                let next = &list[(k + if back { -1 } else { 1 }).clamp(0, list.len() as i64 - 1) as usize];
                // El programa al aire se elige con "ahora"; los demás con su inicio.
                self.st.borrow_mut().guide.time = if next.start <= t && t < next.end { t } else { next.start };
            }
            (gdk::Key::Return | gdk::Key::KP_Enter, _) | (_, Some(' ')) => {
                self.tune_guide(false);
                return true;
            }
            (_, Some('r')) => {
                self.tune_guide(true);
                return true;
            }
            (gdk::Key::Escape, _) | (_, Some('g')) => {
                self.close_layer();
                return true;
            }
            (_, Some('q')) => {
                self.window.close();
                return true;
            }
            _ => return true,
        }
        self.render_guide();
        true
    }

    /// Enter: el canal en vivo, o la repetición de un programa ya emitido.
    /// `from_start` (r): el programa al aire desde su comienzo.
    fn tune_guide(self: &Rc<Self>, from_start: bool) {
        let Some(ch) = self.guide_channel() else { return };
        let (show, placeholder) = self.guide_focused(&ch);
        let t = now();
        let airing = placeholder || (show.start <= t && t < show.end);
        if airing {
            if from_start && !placeholder {
                if !ch.start_over && ch.reverse_epg <= 0 {
                    self.toast("Este canal no permite retroceder", "Solo se puede ver en vivo.", None);
                    return;
                }
                self.close_layer();
                self.tune_at(ch.id, Mode::StartOver(show), Some(0.0), false);
                return;
            }
            self.close_layer();
            let same = {
                let st = self.st.borrow();
                st.current == Some(ch.id) && st.mode == Mode::Live
            };
            if same {
                self.show_banner();
            } else {
                self.tune(ch.id, Mode::Live);
            }
        } else if show.end <= t {
            if replayable(&ch, &show) {
                self.close_layer();
                self.tune_at(ch.id, Mode::Replay(show), Some(0.0), false);
            } else {
                self.toast("Este programa ya no está disponible", &format!("{} no guarda programas ya emitidos.", ch.name), None);
            }
        } else {
            self.toast("Este programa aún no comienza", &format!("Empieza a las {}.", self.clock(show.start)), None);
        }
    }
}
