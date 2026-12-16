# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project

Native Linux client for Zapping (zappingtv.com, Chilean live TV) in Rust + GTK4 + libadwaita + libmpv. It speaks the private API of the Android TV app (`com.zappingtv.tv` 2.6.3) and its webplayer variant (app.zapping.com/webplayer); the APK in the repo root is the reverse-engineering reference for endpoints and behavior. Keyboard-driven, TV-style UI. README.md (in Spanish) documents features, keybindings and the API flow.

Code comments, UI strings and README are in **Spanish** — keep new comments and user-facing text in Spanish.

## Commands

```sh
cargo run --release            # run (needs gtk4 >= 4.16, libadwaita >= 1.6, webkitgtk-6.0, libmpv, sqlite, fontconfig)
ZAPPING_DEBUG=1 cargo run      # mpv verbose log on the terminal + the stream URLs being played
cargo build / cargo clippy
```

`cargo test` runs the few unit tests (e.g. `api::tests`). Runtime state: `~/.config/zapping/{session,settings}.json`, image cache in `~/.cache/zapping/`.

## Architecture

Single binary; `main.rs` registers fonts, prunes the image cache and builds `app::App`.

- **Threading model.** Everything lives on the GTK main thread (`Rc`/`RefCell`, no `Send` app state). `api.rs` uses blocking `ureq`; every API call is run via `app::blocking(...)` (wraps `gio::spawn_blocking`) inside `glib::spawn_future_local` tasks. `Api` is `Clone` with tokens behind `Arc<Mutex>` so it can move into worker closures.
- **Staleness guards instead of cancellation.** `State.gen` is bumped on every (re)start of the session (`App::start` → `bump_gen`); async tasks capture `gen` and bail out if `app.stale(gen)`. Tuning uses the same pattern with `State.tune_seq`. Follow this when adding async work.
- **Timers.** `App::after(Timer::X, ms, f)` / `App::cancel(Timer::X)` — one keyed, replaceable timeout per `Timer` variant (banner, volume, toast, retry, cursor…).
- **`App` is split across files.** `app.rs` holds session flow (link → login → heartbeat → channels → EPG), tuning/playback, OSD, menus, PIN and the central `on_key` dispatcher; `guide.rs` adds the EPG guide as another `impl App` block (with `GuideState` in `State.guide`). `State.layer` (`Layer` enum) decides which overlay owns the keyboard; `State.mode` (`Live` / `StartOver(Show)` / `Replay(Show)`) is the playback mode.
- **`ui.rs`** only builds widgets and returns plain structs of handles (`Ui`, `Banner`, `Guide`, …); behavior lives in `app.rs`/`guide.rs`.
- **`mpv.rs`** is hand-written FFI to libmpv (linked via `#[link(name = "mpv")]`, no bindings crate) rendering through the OpenGL render API into a `gtk::GLArea`. mpv callbacks fire on mpv threads and only poke an `async_channel`; events are drained on the main loop. GL proc addresses come from EGL (or GLX fallback) loaded with `libloading`. mpv requires `LC_NUMERIC=C`, which `App::new` sets after GTK init.
- **Styling.** `style.css` is authored in px for a 1920×1080 canvas; `style.rs` rewrites every `Npx` by the window scale factor and reloads the provider on resize (the guide, which positions things in code, is re-laid-out when scale changes). Fonts (Sora, Figtree, JetBrains Mono in `assets/fonts/`) are embedded with `include_bytes!` and registered with fontconfig at startup. Visual language is the LiveTV Design System (dark, lime accent).
- **Two API variants, one client.** `api::Device` (`AndroidTv` | `Web`) is stored in `session.json` and selects the `{device}` path segment (`androidtv` vs `webplayer`; the web uses `smarttv` for playcanal/PIN and `channelsfilteredforuser` instead of `init`). Tokens are kept per variant (cross-use is untested). Login paths: Smart TV code (`activate`, AndroidTv) or web session (Web). With no session, `offer_browser_session` first scans browser profiles (`cookies.rs`) and offers to reuse the session; `w` on the activate screen opens the official login page in a WebKitGTK window (`weblogin.rs`; the web login always requires reCAPTCHA, so there is no native form). Both web paths end in `Api::web_session(&[Cookie])`: it first GETs `caucau.zapping.com/watch` with the caucau cookies (what the dashboard's "Ver TV" does; it refreshes the short-lived legacy webplayer session via Set-Cookie), then GETs `app.zapping.com/webplayer` without following redirects and reads the `loginToken`/`uuid` hidden inputs. Cookies carry their domain, so per-host `Cookie` headers are built like a browser would. **The web session is bound to the exact User-Agent of the browser that logged in**: `loginWithToken` returns `status:false` and streams return 403 with any other UA. `cookies.rs` builds each browser's UA from the version in its profile, the WebView passes WebKit's UA, and `session.json` stores it; `Api` uses it for every call in Web mode and `connect_session` sets it on mpv (`user-agent`).
- **`App` lifetime.** `main.rs` keeps the `Rc<App>` in a thread-local; signal handlers, timers and controllers only hold `Weak` refs, so without it the App is dropped as soon as no async task is running and the UI silently stops responding.
- **API hosts** (see the doc comment at the top of `api.rs`): benja (device linking, `loginWithToken`), drhouse (play session/`playToken`, heartbeat), alquinta (channels with URLs, init, parental PIN), charly (EPG), davinci (images). Responses are `{status, data}`; request bodies are form-encoded. Streams are plain HLS (no DRM); `?token=<playToken>` and `startTime`/`endTime` are appended when needed for start-over/replay. The heartbeat also carries server commands (logout, reload channels, change channel, notices) handled in `app.rs`.
