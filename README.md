# Zapping para Linux

Cliente nativo de [Zapping](https://www.zappingtv.com) para Linux, hecho en **Rust + GTK4 + libadwaita + libmpv**, con el estilo del LiveTV Design System: tema oscuro, acento lima, Sora, Figtree y JetBrains Mono. Se maneja con el teclado, como un televisor. Habla con la misma API que la app de Android TV (`com.zappingtv.tv` 2.6.3): no necesita la app ni un navegador.

![Banner del canal](docs/screenshots/banner.jpg)

| Guía de programación | Ajustes |
|---|---|
| ![Guía](docs/screenshots/guide.jpg) | ![Ajustes](docs/screenshots/settings.jpg) |

![Ayuda de teclas](docs/screenshots/help.jpg)

## Qué hace

- **Iniciar sesión** de tres formas, y la sesión queda guardada:
  - **Sesión del navegador**: sin sesión, primero busca una de Zapping en Firefox o Chrome (también Chromium, Brave, Edge, Vivaldi y LibreWolf) y ofrece usarla.
  - **Código de Smart TV**: un código de 5 dígitos y un QR (`zapping.com/smart`), como en un Smart TV.
  - **Correo y clave** (`w`): la página oficial de login en una ventana de WebKitGTK, con su reCAPTCHA (también sirven Google y Apple).
- **Canales en vivo** de tu plan, en HLS con mpv (decodificación por hardware cuando se puede). Zapping con ↑↓, número de canal con los dígitos y canal anterior con ⌫.
- **Banner de canal** con el logo, el número, el nombre, el programa en curso, su progreso y lo que sigue.
- **Guía de programación** (`g`) con todos los canales, el detalle y la foto del programa elegido. Enter sintoniza el canal; sobre un programa ya emitido, si el canal guarda repeticiones, lo reproduce desde su inicio.
- **Desde el inicio** (`r`), **pausa** (Espacio) y **retroceder/adelantar** (←→ de a 30 s) en los canales que lo permiten; `e` vuelve al vivo.
- **Favoritos** (`*`) y categorías (`c`): todos los canales o solo los favoritos.
- **Control parental**: los canales con PIN lo piden antes de reproducir.
- **Ajustes** (`o`): calidad (automática, alta o baja), subtítulos, baja latencia, HEVC, reloj de 24 horas y cerrar sesión.
- **Heartbeat** con el servidor, como la app: mantiene la sesión y atiende sus pedidos (cerrar sesión, recargar canales, cambiar de canal, avisos).

## Requisitos

GTK ≥ 4.16, libadwaita ≥ 1.6, WebKitGTK 6.0, libmpv, SQLite, fontconfig y Rust. Para tomar la sesión de Chrome hace falta `secret-tool` (libsecret). En Arch Linux:

```sh
sudo pacman -S --needed gtk4 libadwaita webkitgtk-6.0 mpv sqlite libsecret rust
```

## Uso

```sh
cargo run --release
```

La primera vez busca tu sesión de Zapping en los navegadores y, si la encuentra, pregunta si usarla (Enter sí, Esc no). Si no, muestra un código: ingrésalo en [zapping.com/smart](https://www.zapping.com/smart) desde el celular o el computador, o escanea el QR; o presiona `w` para iniciar sesión con correo y clave. La sesión se guarda en `~/.config/zapping/session.json` y los ajustes, favoritos y el último canal en `~/.config/zapping/settings.json`. Los logos quedan en `~/.cache/zapping/`.

`ZAPPING_DEBUG=1 cargo run` muestra el log de mpv y las URLs que se reproducen.

## Teclas

| Tecla | Acción |
|---|---|
| ↑ ↓ · RePág AvPág | canal siguiente / anterior |
| 0–9 | ir a un canal por número |
| ⌫ | canal anterior |
| Enter · `i` | mostrar u ocultar el banner del canal |
| `g` | guía de programación |
| `c` | categorías (todos, favoritos), ajustes y cerrar sesión |
| `*` | agregar o quitar de favoritos |
| `r` | ver el programa desde el inicio |
| ← → | retroceder / adelantar 30 s |
| Espacio | pausa |
| `e` | volver al vivo |
| `m` · `+` `−` | silenciar · volumen |
| `s` | subtítulos |
| `o` | ajustes |
| `f` · F11 | pantalla completa |
| `?` | ayuda |
| `q` · Esc | salir |

En la guía: ↑↓ canal, ←→ programa, Enter ver, `r` desde el inicio, Esc cerrar.

## Cómo funciona

| Archivo | Qué hace |
|---|---|
| `src/api.rs` | Cliente de la API de Zapping, en sus variantes Android TV y webplayer (vinculación, sesión, heartbeat, canales, EPG, PIN). |
| `src/cookies.rs` | Cookies de app.zapping.com en los perfiles de Firefox y Chrome (y derivados). |
| `src/weblogin.rs` | Login web en una ventana de WebKitGTK. |
| `src/mpv.rs` | FFI de libmpv y el `GtkGLArea` donde mpv dibuja el video (API de render OpenGL). |
| `src/app.rs` | Flujo de la sesión, reproducción, OSD, menús y teclado. |
| `src/guide.rs` | Guía de programación. |
| `src/ui.rs` | Construcción de los widgets. |
| `src/style.css`, `src/style.rs` | Design system en px de 1920×1080, reescalado al tamaño de la ventana; fuentes incluidas en el binario. |
| `src/images.rs` | Logos y fotos de programas, con caché. |

El flujo es el mismo de la app de Android TV: `getcode` y `linked` (benja) para vincular → `loginWithToken` → login en drhouse, que entrega el `playToken` → heartbeat cada `nextHB` segundos → `init` y `channelswithurl` (alquinta) → `nowplaying` (charly) para la EPG. Cada canal trae la URL de su stream HLS. Si el canal lo pide, se le agrega `?token=<playToken>`, y para "desde el inicio" y repetición, `startTime`/`endTime`. No hay DRM.

La web usa la misma API con `{device}` = `webplayer` (playcanal y el PIN parental, con `smarttv`, y `channelsfilteredforuser` en lugar de `init`). Su `loginToken` (un JWT) viene en un campo oculto del HTML de `app.zapping.com/webplayer`, junto con el `uuid`; esa página lo arma con la cookie de sesión y, sin sesión, redirige. Esa sesión del webplayer expira; la que dura es la de `caucau.zapping.com`, y el botón "Ver TV" del dashboard la renueva con `GET caucau.zapping.com/watch`. Por eso los dos caminos web terminan igual: se consiguen las cookies de zapping.com (del WebView después del login, o del perfil de un navegador), se llama a `/watch` con las de caucau, se suman las cookies que devuelve y se pide `/webplayer`. El login de la web (`caucau.zapping.com/login/user`) exige siempre un reCAPTCHA, así que no hay formulario nativo. La sesión de la web queda ligada al User-Agent del navegador donde se inició: `loginWithToken` rechaza el token con otro, y los streams responden 403. Por eso se usa el del navegador (armado con la versión que anota su perfil) o el del WebView, en la API y en mpv. La sesión guarda con qué variante se obtuvo el token y ese User-Agent (`device` y `user_agent` en `session.json`).

## Licencia

[GPL-3.0 o posterior](LICENSE). Las fuentes de `assets/fonts/` tienen su propia licencia, la [SIL Open Font License](assets/fonts/OFL.txt).
