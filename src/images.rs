//! Imágenes de davinci.zappingtv.com: logos de canal y fotos de programas.
//! Se bajan en un hilo y quedan en memoria; los logos además en disco
//! (~/.cache/zapping/images/, 7 días), para no pedirlos en cada inicio.
//!
//! `show(picture, url)` deja la imagen en un `gtk::Picture` cuando llega. El
//! Picture guarda la URL que espera en su nombre de widget: si mientras se
//! baja ya se le pidió otra (zapping rápido, guía), la que llega tarde se
//! descarta.

use crate::config::cache_dir;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::RefCell;
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, SystemTime};

const DISK_TTL: Duration = Duration::from_secs(7 * 24 * 3600);
/// Fotos de programas en memoria; al pasar este número se vacía la caché.
const MAX_MEMORY: usize = 600;

pub struct Images {
    agent: ureq::Agent,
    memory: RefCell<HashMap<String, gdk::Texture>>,
    loading: RefCell<HashSet<String>>,
    waiting: RefCell<HashMap<String, Vec<gtk::Picture>>>,
}

fn disk_path(url: &str) -> PathBuf {
    let mut h = DefaultHasher::new();
    url.hash(&mut h);
    cache_dir().join("images").join(format!("{:016x}", h.finish()))
}

fn read_disk(url: &str) -> Option<Vec<u8>> {
    let path = disk_path(url);
    let age = std::fs::metadata(&path).ok()?.modified().ok()?.elapsed().unwrap_or_default();
    (age < DISK_TTL).then(|| std::fs::read(&path).ok()).flatten()
}

fn download(agent: &ureq::Agent, url: &str) -> Option<Vec<u8>> {
    let mut res = agent.get(url).header("User-Agent", crate::api::USER_AGENT).call().ok()?;
    if !res.status().is_success() {
        return None;
    }
    res.body_mut().with_config().limit(8 * 1024 * 1024).read_to_vec().ok()
}

fn write_disk(url: &str, data: &[u8]) {
    let path = disk_path(url);
    let tmp = path.with_extension("tmp");
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if std::fs::write(&tmp, data).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

impl Images {
    pub fn new(agent: ureq::Agent) -> Rc<Self> {
        Rc::new(Self {
            agent,
            memory: RefCell::default(),
            loading: RefCell::default(),
            waiting: RefCell::default(),
        })
    }

    /// Muestra `url` en `picture` (o nada con None). `keep` guarda la imagen en
    /// disco (logos).
    pub fn show(self: &Rc<Self>, picture: &gtk::Picture, url: Option<&str>, keep: bool) {
        let url = url.unwrap_or_default();
        if picture.widget_name() == url {
            return;
        }
        picture.set_widget_name(url);
        picture.set_paintable(None::<&gdk::Paintable>);
        if url.is_empty() {
            return;
        }
        if let Some(tex) = self.memory.borrow().get(url) {
            picture.set_paintable(Some(tex));
            return;
        }
        self.waiting.borrow_mut().entry(url.to_string()).or_default().push(picture.clone());
        if !self.loading.borrow_mut().insert(url.to_string()) {
            return;
        }
        let this = self.clone();
        let url = url.to_string();
        let agent = self.agent.clone();
        glib::spawn_future_local(async move {
            let u = url.clone();
            let data = gio::spawn_blocking(move || {
                if keep {
                    if let Some(d) = read_disk(&u) {
                        return Some(d);
                    }
                }
                let d = download(&agent, &u)?;
                if keep {
                    write_disk(&u, &d);
                }
                Some(d)
            })
            .await
            .ok()
            .flatten();
            this.loading.borrow_mut().remove(&url);
            let pictures = this.waiting.borrow_mut().remove(&url).unwrap_or_default();
            let Some(tex) = data.and_then(|d| gdk::Texture::from_bytes(&glib::Bytes::from_owned(d)).ok()) else { return };
            {
                let mut memory = this.memory.borrow_mut();
                if memory.len() > MAX_MEMORY {
                    memory.clear();
                }
                memory.insert(url.clone(), tex.clone());
            }
            for p in pictures {
                if p.widget_name() == url {
                    p.set_paintable(Some(&tex));
                }
            }
        });
    }
}

/// Borra las imágenes de disco vencidas (al iniciar).
pub fn prune_disk() {
    let Ok(entries) = std::fs::read_dir(cache_dir().join("images")) else { return };
    for e in entries.flatten() {
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .map(|t| SystemTime::now().duration_since(t).unwrap_or_default() > DISK_TTL * 4)
            .unwrap_or(false);
        if old {
            let _ = std::fs::remove_file(e.path());
        }
    }
}
