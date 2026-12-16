//! Zapping para Linux: cliente nativo de zappingtv.com (GTK4 + libadwaita +
//! libmpv) con el estilo del LiveTV Design System. Ver README.md.

mod api;
mod app;
mod config;
mod cookies;
mod guide;
mod images;
mod mpv;
mod style;
mod ui;
mod weblogin;

use adw::prelude::*;
use gtk::glib;

thread_local! {
    static APP: std::cell::RefCell<Option<std::rc::Rc<app::App>>> = const { std::cell::RefCell::new(None) };
}

fn main() -> glib::ExitCode {
    style::register_fonts();
    images::prune_disk();
    let application = adw::Application::builder().application_id("io.github.juancri.Zapping").build();
    application.connect_activate(|application| {
        if let Some(window) = application.active_window() {
            window.present();
            return;
        }
        let app = app::App::new(application);
        app.window.present();
        // El App vive lo mismo que la aplicación. Los controladores y
        // temporizadores solo guardan referencias débiles: sin esta, el App se
        // liberaría apenas no quedara ninguna tarea en curso (por ejemplo, en
        // la pantalla que ofrece la sesión del navegador).
        APP.with(|a| *a.borrow_mut() = Some(app));
    });
    // Los argumentos no son para GTK.
    let code = application.run_with_args::<&str>(&[]);
    APP.with(|a| a.borrow_mut().take());
    code
}
