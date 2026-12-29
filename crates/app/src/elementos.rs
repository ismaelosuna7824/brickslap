//! Partes visuales sin estado.

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// Bytes como los muestra el Administrador de tareas.
pub fn megas(bytes: usize) -> String {
    format!("{:.0} MB", bytes as f64 / (1024. * 1024.))
}

/// Un lado del encastre: lo de Windows o su reemplazo.
pub fn pieza(
    icono: IconName,
    nombre: impl Into<SharedString>,
    detalle: impl Into<SharedString>,
    puesta: bool,
    cx: &App,
) -> impl IntoElement {
    let tema = cx.theme();
    h_flex()
        .flex_1()
        .min_w_0()
        .gap_3()
        .p_4()
        .rounded(tema.radius_2xl())
        .border_1()
        .border_color(if puesta { tema.primary } else { tema.border })
        .when(puesta, |d| d.bg(tema.group_box))
        .when(!puesta, |d| d.border_dashed().text_color(tema.muted_foreground))
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size_11()
                .rounded(tema.radius_lg)
                .bg(if puesta { tema.primary } else { tema.muted })
                .when(puesta, |d| d.text_color(tema.primary_foreground))
                .child(Icon::new(icono).size_6()),
        )
        .child(textos(nombre, detalle, cx))
}

/// La unión entre los dos lados.
pub fn union(puesta: bool, cx: &App) -> impl IntoElement {
    let tema = cx.theme();
    let color = if puesta { tema.primary } else { tema.border };
    let linea = || div().w_3().h(px(2.)).flex_none().bg(color);
    h_flex()
        .flex_none()
        .child(linea())
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size_9()
                .rounded_full()
                .border_2()
                .border_color(color)
                .when(puesta, |d| d.bg(tema.primary).text_color(tema.primary_foreground))
                .when(!puesta, |d| d.text_color(tema.muted_foreground))
                .child(Icon::new(if puesta { IconName::Link2 } else { IconName::ArrowRight })),
        )
        .child(linea())
}

pub fn seccion(
    titulo: &'static str,
    filas: impl IntoIterator<Item = AnyElement>,
    cx: &App,
) -> impl IntoElement {
    v_flex().gap_2().child(div().text_sm().font_semibold().child(titulo)).child(lista(filas, cx))
}

pub fn lista(filas: impl IntoIterator<Item = AnyElement>, cx: &App) -> impl IntoElement {
    let tema = cx.theme();
    v_flex()
        .rounded(tema.radius_lg)
        .border_1()
        .border_color(tema.border)
        .overflow_hidden()
        .children(filas.into_iter().enumerate().map(|(i, fila)| {
            div().when(i > 0, |d| d.border_t_1().border_color(tema.border)).child(fila)
        }))
}

pub fn fila() -> Div {
    h_flex().min_h(px(60.)).px_4().py_2().gap_3()
}

pub fn textos(
    titulo: impl Into<SharedString>,
    detalle: impl Into<SharedString>,
    cx: &App,
) -> impl IntoElement {
    v_flex()
        .flex_1()
        .min_w_0()
        .gap_1()
        .child(div().truncate().font_medium().child(titulo.into()))
        .child(
            div()
                .text_sm()
                .truncate()
                .text_color(cx.theme().muted_foreground)
                .child(detalle.into()),
        )
}
