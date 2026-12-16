//! Hoja de estilo y fuentes.
//!
//! style.css está escrita en px de una pantalla de 1920×1080, como los OSD de
//! livetv. GTK no tiene `zoom`: al cambiar el tamaño de la ventana se vuelve a
//! cargar la hoja con cada valor en px multiplicado por la escala.
//!
//! Las fuentes del design system (Sora, Figtree y JetBrains Mono, licencia
//! OFL) van dentro del binario; al iniciar se copian a ~/.cache/zapping/fonts
//! y se registran en fontconfig solo para este proceso.

use gtk::gdk;
use std::ffi::{c_char, c_int, c_void, CString};

const CSS: &str = include_str!("style.css");
const FONTS: [(&str, &[u8]); 3] = [
    ("Sora-Variable.ttf", include_bytes!("../assets/fonts/Sora-Variable.ttf")),
    ("Figtree-Variable.ttf", include_bytes!("../assets/fonts/Figtree-Variable.ttf")),
    ("JetBrainsMono-Variable.ttf", include_bytes!("../assets/fonts/JetBrainsMono-Variable.ttf")),
];

#[link(name = "fontconfig")]
extern "C" {
    fn FcConfigAppFontAddDir(config: *mut c_void, dir: *const c_char) -> c_int;
}

/// Se llama antes de iniciar GTK (Pango lee fontconfig al crear su mapa de
/// fuentes).
pub fn register_fonts() {
    let dir = crate::config::cache_dir().join("fonts");
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    for (name, data) in FONTS {
        let path = dir.join(name);
        let same = std::fs::metadata(&path).map(|m| m.len() == data.len() as u64).unwrap_or(false);
        if !same && std::fs::write(&path, data).is_err() {
            return;
        }
    }
    if let Ok(dir) = CString::new(dir.to_string_lossy().as_bytes()) {
        unsafe { FcConfigAppFontAddDir(std::ptr::null_mut(), dir.as_ptr()) };
    }
}

/// La hoja con cada `Npx` multiplicado por `scale`. Un borde de 1 px no baja
/// de 1 px (desaparecería).
fn scaled(scale: f64) -> String {
    let mut out = String::with_capacity(CSS.len());
    let bytes = CSS.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        let starts_number = c.is_ascii_digit() && (i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'#'));
        if starts_number {
            let mut j = i;
            while j < bytes.len() && (bytes[j].is_ascii_digit() || bytes[j] == b'.') {
                j += 1;
            }
            if CSS[j..].starts_with("px") {
                let n: f64 = CSS[i..j].parse().unwrap_or(0.0);
                let v = n * scale;
                let v = if n >= 1.0 && v < 1.0 { 1.0 } else { v };
                out.push_str(&format!("{v:.2}px"));
                i = j + 2;
                continue;
            }
            out.push_str(&CSS[i..j]);
            i = j;
            continue;
        }
        let ch = CSS[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

pub struct Style {
    provider: gtk::CssProvider,
    scale: std::cell::Cell<f64>,
}

impl Style {
    pub fn new() -> Self {
        let provider = gtk::CssProvider::new();
        if let Some(display) = gdk::Display::default() {
            gtk::style_context_add_provider_for_display(&display, &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
        }
        let style = Self { provider, scale: std::cell::Cell::new(0.0) };
        style.set_scale(1.0);
        style
    }

    pub fn scale(&self) -> f64 {
        self.scale.get()
    }

    /// Devuelve si cambió (para rehacer lo que se posiciona en código).
    pub fn set_scale(&self, scale: f64) -> bool {
        if (scale - self.scale.get()).abs() < 0.005 {
            return false;
        }
        self.scale.set(scale);
        self.provider.load_from_string(&scaled(scale));
        true
    }
}
