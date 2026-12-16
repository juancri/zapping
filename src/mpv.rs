//! Reproductor: libmpv con su API de render (OpenGL) dibujando en un
//! `gtk::GLArea`. mpv baja y decodifica el HLS (con decodificación por
//! hardware si hay) y GTK compone los OSD encima.
//!
//! Los callbacks de mpv (wakeup y update) llegan desde sus hilos: solo mandan
//! un aviso por un canal, y el loop principal de GTK lee los eventos
//! (`mpv_wait_event`) o pide redibujar el GLArea.

use gtk::glib;
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::rc::Rc;
use std::sync::OnceLock;

#[repr(C)]
struct MpvHandle {
    _private: [u8; 0],
}

#[repr(C)]
struct MpvRenderContext {
    _private: [u8; 0],
}

#[repr(C)]
struct MpvEvent {
    event_id: c_int,
    error: c_int,
    reply_userdata: u64,
    data: *mut c_void,
}

#[repr(C)]
struct MpvEventEndFile {
    reason: c_int,
    error: c_int,
    playlist_entry_id: i64,
    playlist_insert_id: i64,
    playlist_insert_num_entries: c_int,
}

#[repr(C)]
struct MpvEventProperty {
    name: *const c_char,
    format: c_int,
    data: *mut c_void,
}

#[repr(C)]
struct MpvRenderParam {
    kind: c_int,
    data: *mut c_void,
}

#[repr(C)]
struct MpvOpenglInitParams {
    get_proc_address: Option<unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void>,
    get_proc_address_ctx: *mut c_void,
}

#[repr(C)]
struct MpvOpenglFbo {
    fbo: c_int,
    w: c_int,
    h: c_int,
    internal_format: c_int,
}

const FORMAT_FLAG: c_int = 3;
const FORMAT_DOUBLE: c_int = 5;

const EVENT_NONE: c_int = 0;
const EVENT_SHUTDOWN: c_int = 1;
const EVENT_END_FILE: c_int = 7;
const EVENT_FILE_LOADED: c_int = 8;
const EVENT_PLAYBACK_RESTART: c_int = 21;
const EVENT_PROPERTY_CHANGE: c_int = 22;

const RENDER_PARAM_INVALID: c_int = 0;
const RENDER_PARAM_API_TYPE: c_int = 1;
const RENDER_PARAM_OPENGL_INIT_PARAMS: c_int = 2;
const RENDER_PARAM_OPENGL_FBO: c_int = 3;
const RENDER_PARAM_FLIP_Y: c_int = 4;

const END_FILE_EOF: c_int = 0;
const END_FILE_ERROR: c_int = 4;

#[link(name = "mpv")]
extern "C" {
    fn mpv_create() -> *mut MpvHandle;
    fn mpv_initialize(ctx: *mut MpvHandle) -> c_int;
    fn mpv_terminate_destroy(ctx: *mut MpvHandle);
    fn mpv_set_option_string(ctx: *mut MpvHandle, name: *const c_char, data: *const c_char) -> c_int;
    fn mpv_set_property_string(ctx: *mut MpvHandle, name: *const c_char, data: *const c_char) -> c_int;
    fn mpv_command(ctx: *mut MpvHandle, args: *mut *const c_char) -> c_int;
    fn mpv_observe_property(ctx: *mut MpvHandle, userdata: u64, name: *const c_char, format: c_int) -> c_int;
    fn mpv_wait_event(ctx: *mut MpvHandle, timeout: f64) -> *mut MpvEvent;
    fn mpv_set_wakeup_callback(ctx: *mut MpvHandle, cb: Option<unsafe extern "C" fn(*mut c_void)>, d: *mut c_void);
    fn mpv_error_string(error: c_int) -> *const c_char;
    fn mpv_render_context_create(res: *mut *mut MpvRenderContext, mpv: *mut MpvHandle, params: *mut MpvRenderParam) -> c_int;
    fn mpv_render_context_set_update_callback(
        ctx: *mut MpvRenderContext,
        cb: Option<unsafe extern "C" fn(*mut c_void)>,
        d: *mut c_void,
    );
    fn mpv_render_context_update(ctx: *mut MpvRenderContext) -> u64;
    fn mpv_render_context_render(ctx: *mut MpvRenderContext, params: *mut MpvRenderParam) -> c_int;
    fn mpv_render_context_free(ctx: *mut MpvRenderContext);
}

#[derive(Debug)]
pub enum Event {
    FileLoaded,
    PlaybackRestart,
    /// Terminó el stream: `error` si fue por un error (y su mensaje).
    EndFile { eof: bool, error: Option<String> },
    Flag(&'static str, bool),
    Double(&'static str, Option<f64>),
}

/// Propiedades que se observan; el índice va como userdata.
const OBSERVED: [(&str, c_int); 4] = [
    ("paused-for-cache", FORMAT_FLAG),
    ("pause", FORMAT_FLAG),
    ("time-pos", FORMAT_DOUBLE),
    ("core-idle", FORMAT_FLAG),
];

fn cstr(s: &str) -> CString {
    CString::new(s).unwrap_or_default()
}

fn error_string(code: c_int) -> String {
    unsafe { CStr::from_ptr(mpv_error_string(code)).to_string_lossy().into_owned() }
}

/// Aviso desde un hilo de mpv al loop de GTK. El puntero apunta a un Sender
/// que vive lo que dura el proceso.
unsafe extern "C" fn notify(data: *mut c_void) {
    let tx = &*(data as *const async_channel::Sender<()>);
    let _ = tx.try_send(());
}

fn leak_sender(tx: async_channel::Sender<()>) -> *mut c_void {
    Box::into_raw(Box::new(tx)) as *mut c_void
}

pub struct Mpv {
    handle: *mut MpvHandle,
    handler: RefCell<Option<Box<dyn Fn(Event)>>>,
}

impl Mpv {
    pub fn new(options: &[(&str, &str)]) -> Result<Rc<Self>, String> {
        let handle = unsafe { mpv_create() };
        if handle.is_null() {
            return Err("No se pudo crear el reproductor (libmpv)".into());
        }
        for (k, v) in options {
            let (k, v) = (cstr(k), cstr(v));
            let r = unsafe { mpv_set_option_string(handle, k.as_ptr(), v.as_ptr()) };
            if r < 0 {
                eprintln!("mpv: opción {k:?}={v:?}: {}", error_string(r));
            }
        }
        let r = unsafe { mpv_initialize(handle) };
        if r < 0 {
            return Err(format!("No se pudo iniciar mpv: {}", error_string(r)));
        }
        let mpv = Rc::new(Self { handle, handler: RefCell::new(None) });
        for (i, (name, format)) in OBSERVED.iter().enumerate() {
            let n = cstr(name);
            unsafe { mpv_observe_property(handle, i as u64, n.as_ptr(), *format) };
        }

        let (tx, rx) = async_channel::unbounded::<()>();
        unsafe { mpv_set_wakeup_callback(handle, Some(notify), leak_sender(tx)) };
        let weak = Rc::downgrade(&mpv);
        glib::spawn_future_local(async move {
            while rx.recv().await.is_ok() {
                while rx.try_recv().is_ok() {}
                let Some(mpv) = weak.upgrade() else { break };
                mpv.drain_events();
            }
        });
        Ok(mpv)
    }

    pub fn on_event(&self, f: impl Fn(Event) + 'static) {
        *self.handler.borrow_mut() = Some(Box::new(f));
    }

    fn drain_events(&self) {
        loop {
            let ev = unsafe { &*mpv_wait_event(self.handle, 0.0) };
            let event = match ev.event_id {
                EVENT_NONE => break,
                EVENT_SHUTDOWN => break,
                EVENT_FILE_LOADED => Event::FileLoaded,
                EVENT_PLAYBACK_RESTART => Event::PlaybackRestart,
                EVENT_END_FILE => {
                    let end = unsafe { &*(ev.data as *const MpvEventEndFile) };
                    match end.reason {
                        END_FILE_EOF => Event::EndFile { eof: true, error: None },
                        END_FILE_ERROR => Event::EndFile { eof: false, error: Some(error_string(end.error)) },
                        // Detenido o reemplazado por otro stream: no es un fin.
                        _ => continue,
                    }
                }
                EVENT_PROPERTY_CHANGE => {
                    let Some(&(name, _)) = OBSERVED.get(ev.reply_userdata as usize) else { continue };
                    let prop = unsafe { &*(ev.data as *const MpvEventProperty) };
                    match prop.format {
                        FORMAT_FLAG => Event::Flag(name, unsafe { *(prop.data as *const c_int) } != 0),
                        FORMAT_DOUBLE => Event::Double(name, Some(unsafe { *(prop.data as *const f64) })),
                        _ => Event::Double(name, None),
                    }
                }
                _ => continue,
            };
            if let Some(f) = self.handler.borrow().as_ref() {
                f(event);
            }
        }
    }

    pub fn command(&self, args: &[&str]) {
        let owned: Vec<CString> = args.iter().map(|a| cstr(a)).collect();
        let mut ptrs: Vec<*const c_char> = owned.iter().map(|a| a.as_ptr()).collect();
        ptrs.push(std::ptr::null());
        let r = unsafe { mpv_command(self.handle, ptrs.as_mut_ptr()) };
        if r < 0 {
            eprintln!("mpv: {args:?}: {}", error_string(r));
        }
    }

    pub fn set(&self, name: &str, value: &str) {
        let (n, v) = (cstr(name), cstr(value));
        let r = unsafe { mpv_set_property_string(self.handle, n.as_ptr(), v.as_ptr()) };
        if r < 0 {
            eprintln!("mpv: {name}={value}: {}", error_string(r));
        }
    }

    /// Abre un stream. `start` en segundos desde el comienzo (None: el
    /// comportamiento normal, que en un live es el borde del vivo).
    pub fn load(&self, url: &str, start: Option<f64>, paused: bool) {
        self.set("start", &start.map(|s| format!("{s:.0}")).unwrap_or_else(|| "none".into()));
        self.set("pause", if paused { "yes" } else { "no" });
        self.command(&["loadfile", url, "replace"]);
    }

    pub fn stop(&self) {
        self.command(&["stop"]);
    }
}

impl Drop for Mpv {
    fn drop(&mut self) {
        unsafe { mpv_terminate_destroy(self.handle) };
    }
}

/// Funciones de OpenGL para mpv. GTK usa EGL (Wayland y X11); con GLX
/// (GDK_DEBUG=gl-glx) se buscan en libGL.
struct GlLoader {
    egl_current: Option<unsafe extern "C" fn() -> *mut c_void>,
    egl_get: Option<unsafe extern "C" fn(*const c_char) -> *mut c_void>,
    glx_get: Option<unsafe extern "C" fn(*const c_char) -> *mut c_void>,
    _libs: Vec<libloading::Library>,
}

fn gl_loader() -> &'static GlLoader {
    static LOADER: OnceLock<GlLoader> = OnceLock::new();
    LOADER.get_or_init(|| unsafe {
        let mut libs = Vec::new();
        let mut loader = GlLoader { egl_current: None, egl_get: None, glx_get: None, _libs: Vec::new() };
        if let Ok(lib) = libloading::Library::new("libEGL.so.1") {
            loader.egl_current = lib.get(b"eglGetCurrentContext\0").ok().map(|s| *s);
            loader.egl_get = lib.get(b"eglGetProcAddress\0").ok().map(|s| *s);
            libs.push(lib);
        }
        if let Ok(lib) = libloading::Library::new("libGL.so.1") {
            loader.glx_get = lib.get(b"glXGetProcAddressARB\0").ok().map(|s| *s);
            libs.push(lib);
        }
        loader._libs = libs;
        loader
    })
}

unsafe extern "C" fn get_proc_address(_ctx: *mut c_void, name: *const c_char) -> *mut c_void {
    let gl = gl_loader();
    let egl = gl.egl_current.is_some_and(|f| !f().is_null());
    match (egl, gl.egl_get, gl.glx_get) {
        (true, Some(f), _) => f(name),
        (_, _, Some(f)) => f(name),
        (_, Some(f), None) => f(name),
        _ => std::ptr::null_mut(),
    }
}

type GlGetIntegerv = unsafe extern "C" fn(u32, *mut c_int);
type GlClearColor = unsafe extern "C" fn(f32, f32, f32, f32);
type GlClear = unsafe extern "C" fn(u32);
const GL_FRAMEBUFFER_BINDING: u32 = 0x8CA6;
const GL_COLOR_BUFFER_BIT: u32 = 0x4000;

struct GlFns {
    get_integerv: GlGetIntegerv,
    clear_color: GlClearColor,
    clear: GlClear,
}

fn gl_fn<T>(name: &CStr) -> Option<T> {
    let p = unsafe { get_proc_address(std::ptr::null_mut(), name.as_ptr()) };
    (!p.is_null()).then(|| unsafe { std::mem::transmute_copy(&p) })
}

/// El video: un GLArea donde mpv dibuja cada cuadro.
pub struct Video {
    pub area: gtk::GLArea,
    mpv: Rc<Mpv>,
    render: Cell<*mut MpvRenderContext>,
    gl: RefCell<Option<GlFns>>,
}

impl Video {
    pub fn new(mpv: Rc<Mpv>) -> Rc<Self> {
        let area = gtk::GLArea::new();
        area.set_hexpand(true);
        area.set_vexpand(true);
        area.set_has_depth_buffer(false);
        area.set_has_stencil_buffer(false);
        let video = Rc::new(Self { area, mpv, render: Cell::new(std::ptr::null_mut()), gl: RefCell::new(None) });

        let (tx, rx) = async_channel::unbounded::<()>();
        let tx = leak_sender(tx);
        let weak = Rc::downgrade(&video);
        video.area.connect_realize(move |area| {
            let Some(v) = weak.upgrade() else { return };
            area.make_current();
            if let Some(err) = area.error() {
                eprintln!("GLArea: {err}");
                return;
            }
            v.create_render(tx);
        });

        let weak = Rc::downgrade(&video);
        video.area.connect_unrealize(move |area| {
            let Some(v) = weak.upgrade() else { return };
            area.make_current();
            let ctx = v.render.replace(std::ptr::null_mut());
            if !ctx.is_null() {
                unsafe { mpv_render_context_free(ctx) };
            }
        });

        let weak = Rc::downgrade(&video);
        video.area.connect_render(move |area, _| {
            if let Some(v) = weak.upgrade() {
                v.draw(area);
            }
            glib::Propagation::Stop
        });

        let weak = Rc::downgrade(&video);
        glib::spawn_future_local(async move {
            while rx.recv().await.is_ok() {
                while rx.try_recv().is_ok() {}
                let Some(v) = weak.upgrade() else { break };
                let ctx = v.render.get();
                if !ctx.is_null() {
                    unsafe { mpv_render_context_update(ctx) };
                }
                v.area.queue_render();
            }
        });
        video
    }

    fn create_render(&self, tx: *mut c_void) {
        let api = c"opengl";
        let mut init = MpvOpenglInitParams { get_proc_address: Some(get_proc_address), get_proc_address_ctx: std::ptr::null_mut() };
        let mut params = [
            MpvRenderParam { kind: RENDER_PARAM_API_TYPE, data: api.as_ptr() as *mut c_void },
            MpvRenderParam { kind: RENDER_PARAM_OPENGL_INIT_PARAMS, data: &mut init as *mut _ as *mut c_void },
            MpvRenderParam { kind: RENDER_PARAM_INVALID, data: std::ptr::null_mut() },
        ];
        let mut ctx = std::ptr::null_mut();
        let r = unsafe { mpv_render_context_create(&mut ctx, self.mpv.handle, params.as_mut_ptr()) };
        if r < 0 {
            eprintln!("mpv: no se pudo crear el contexto de render: {}", error_string(r));
            return;
        }
        unsafe { mpv_render_context_set_update_callback(ctx, Some(notify), tx) };
        self.render.set(ctx);
        *self.gl.borrow_mut() = (|| {
            Some(GlFns {
                get_integerv: gl_fn(c"glGetIntegerv")?,
                clear_color: gl_fn(c"glClearColor")?,
                clear: gl_fn(c"glClear")?,
            })
        })();
    }

    fn draw(&self, area: &gtk::GLArea) {
        let gl = self.gl.borrow();
        let ctx = self.render.get();
        let Some(gl) = gl.as_ref() else { return };
        if ctx.is_null() {
            unsafe {
                (gl.clear_color)(0.0, 0.0, 0.0, 1.0);
                (gl.clear)(GL_COLOR_BUFFER_BIT);
            }
            return;
        }
        let scale = area.scale_factor();
        let mut fbo: c_int = 0;
        unsafe { (gl.get_integerv)(GL_FRAMEBUFFER_BINDING, &mut fbo) };
        let mut target = MpvOpenglFbo { fbo, w: area.width() * scale, h: area.height() * scale, internal_format: 0 };
        let mut flip: c_int = 1;
        let mut params = [
            MpvRenderParam { kind: RENDER_PARAM_OPENGL_FBO, data: &mut target as *mut _ as *mut c_void },
            MpvRenderParam { kind: RENDER_PARAM_FLIP_Y, data: &mut flip as *mut _ as *mut c_void },
            MpvRenderParam { kind: RENDER_PARAM_INVALID, data: std::ptr::null_mut() },
        ];
        unsafe { mpv_render_context_render(ctx, params.as_mut_ptr()) };
    }
}
