#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Brickslap: cambia partes de Windows por los programas que prefieras.
//!
//! La ventana solo aplica cambios: lo que se reemplaza o apaga sigue así con Brickslap cerrada.
//! `--admin` corre sin ventana y sin cargar la interfaz (`brickslap_core::sistema`).

mod actualizacion;
mod elementos;
mod vista;

use brickslap_core::{Gestor, sistema, trigger};
use gpui_kit::assets::{Assets, icon_assets};
use gpui_kit::component::{Theme, ThemeConfig, TitleBar};
use gpui_kit::*;
use std::borrow::Cow;
use std::ffi::OsStr;
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::Arc;

icon_assets!(
    Propios,
    [
        Activity,
        ArrowRight,
        Blocks,
        Download,
        Gamepad2,
        Keyboard,
        Link2,
        Lock,
        Monitor,
        MousePointerClick,
        PanelBottom,
        Power,
        ShieldCheck,
        Sparkles,
        Trash
    ]
);

struct Recursos;

const LOGO: &str = "brand/mark.svg";

impl AssetSource for Recursos {
    fn load(&self, ruta: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if ruta == LOGO {
            return Ok(Some(Cow::Borrowed(include_bytes!("../../../assets/mark.svg"))));
        }
        match Propios.load(ruta)? {
            Some(datos) => Ok(Some(datos)),
            None => Assets.load(ruta),
        }
    }

    fn list(&self, ruta: &str) -> Result<Vec<SharedString>> {
        let mut rutas = Assets.list(ruta)?;
        rutas.extend(Propios.list(ruta)?);
        Ok(rutas)
    }
}

/// El tema del kit es blanco y negro; el azul marca lo que está puesto.
fn poner_acento(cx: &mut App) {
    let con_acento = |tema: &ThemeConfig, fondo: &'static str, texto: &'static str| {
        let mut tema = tema.clone();
        let colores = &mut tema.colors;
        colores.primary = Some(fondo.into());
        colores.primary_foreground = Some(texto.into());
        colores.ring = Some(fondo.into());
        // Vacíos: el kit los deriva del primario.
        colores.primary_hover = None;
        colores.primary_active = None;
        colores.button_primary = None;
        colores.button_primary_foreground = None;
        colores.button_primary_hover = None;
        colores.button_primary_active = None;
        Rc::new(tema)
    };
    Theme::update(cx, |tema| {
        tema.light_theme = con_acento(&tema.light_theme, "#2563EB", "#FFFFFF");
        tema.dark_theme = con_acento(&tema.dark_theme, "#60A5FA", "#0A0A0A");
    });
}

fn main() -> ExitCode {
    let mut entorno = std::env::args_os().skip(1);
    let primero = entorno.next();
    let ejecutable = std::env::current_exe().unwrap_or_default();
    if trigger::es_modo(&ejecutable, primero.as_deref()) {
        let mut argumentos: Vec<String> =
            entorno.map(|a| a.to_string_lossy().into_owned()).collect();
        // Con `--trigger` ya quedó consumido; sin él lo primero es el reemplazo.
        if primero.as_deref() != Some(OsStr::new(trigger::ARGUMENTO))
            && let Some(primero) = primero
        {
            argumentos.insert(0, primero.to_string_lossy().into_owned());
        }
        std::process::exit(trigger::cumplir(&argumentos));
    }
    let mut argumentos = std::env::args().skip(1);
    if argumentos.next().as_deref() == Some(sistema::ARGUMENTO) {
        std::process::exit(sistema::cumplir(argumentos));
    }
    let gestor = match Gestor::del_usuario() {
        Ok(gestor) => gestor,
        Err(error) => {
            sistema::mostrar_error("Brickslap", &error.to_string());
            return ExitCode::FAILURE;
        }
    };

    let gestor = Arc::new(gestor);
    application().with_assets(Recursos).run(move |cx| {
        init(cx);
        poner_acento(cx);
        Theme::sync_system_appearance(None, cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        let opciones = WindowOptions {
            window_bounds: Some(WindowBounds::centered(None, size(px(960.), px(760.)), cx)),
            window_min_size: Some(size(px(860.), px(480.))),
            titlebar: Some(TitlebarOptions {
                title: Some("Brickslap".into()),
                ..TitleBar::title_bar_options()
            }),
            ..TitleBar::window_options()
        };
        open_window(opciones, cx, |window, cx| {
            cx.new(|cx| vista::Vista::nueva(gestor, window, cx))
        })
        .detach_and_log_err(cx);
        cx.activate(true);
    });
    ExitCode::SUCCESS
}
