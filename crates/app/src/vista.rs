//! La ventana: la lista de piezas de Windows y, de la elegida, qué la reemplaza y qué se apaga.

use crate::LOGO;
use crate::actualizacion::{self, Nueva};
use crate::elementos::{fila, lista, megas, pieza, seccion, textos, union};
use brickslap_core::catalogo::Catalogo;
use brickslap_core::conector::{self, Conector};
use brickslap_core::pieza::{Accion, Pieza};
use brickslap_core::sistema::{self, Detalle, Inicio, Servicio};
use brickslap_core::{
    Activo, Arranque, Estado, Gestor, Opciones, Pedido, VistaPrevia, memoria, procesos,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::radio::Radio;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, StyledExt as _, Theme,
    TitleBar, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::io;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const MEDIR_CADA: Duration = Duration::from_secs(4);
const BUSCAR_VERSION_CADA: Duration = Duration::from_secs(6 * 60 * 60);
const ALTO_DE_SERVICIO: Pixels = px(60.);

#[derive(Clone, PartialEq)]
enum Tarea {
    Ninguna,
    Cambiando,
    Instalando(String),
    Actualizando,
}

#[derive(PartialEq)]
enum Pagina {
    /// Id de la pieza.
    Pieza(String),
    Limpieza,
    Servicios,
    Inicio,
}

#[derive(Clone, Copy, PartialEq)]
enum Filtro {
    EnUso,
    Todos,
    Apagados,
}

/// Una fila de la página de servicios.
#[derive(Clone)]
struct FilaDeServicio {
    servicio: Servicio,
    descripcion: SharedString,
    estado: SharedString,
    /// Si conviene mostrar el triángulo de advertencia.
    aviso: bool,
    /// La pieza que lo tiene apagado.
    apagado_por: Option<String>,
    /// Windows lo encendió o le devolvió el inicio automático después de apagarlo.
    reencendido: bool,
    deshabilitado: bool,
}

/// Memoria en uso, en bytes.
#[derive(Default)]
struct Medida {
    piezas: HashMap<String, usize>,
    /// Los reemplazos en uso, por id de pieza.
    programas: HashMap<String, usize>,
    /// Todos, del que más usa al que menos.
    servicios: Vec<(Servicio, usize)>,
}

pub struct Vista {
    gestor: Arc<Gestor>,
    catalogo: Arc<Catalogo>,
    instalados: HashMap<String, bool>,
    estado: Estado,
    /// Las apps que arrancan al iniciar sesión.
    arranque: Vec<Arranque>,
    /// Por id de pieza.
    problemas: HashMap<String, String>,
    /// Si el estado guardado no se pudo leer.
    sin_estado: Option<String>,
    /// El programa elegido para cada pieza; siempre uno instalado.
    elegidos: HashMap<String, String>,
    medida: Medida,
    pagina: Pagina,
    buscador: Entity<InputState>,
    filtro: Filtro,
    detalles: HashMap<String, Detalle>,
    /// Nombres de los servicios marcados.
    marcados: HashSet<String>,
    tarea: Tarea,
    /// Una versión de Brickslap más nueva que esta.
    nueva: Option<Nueva>,
    buscando_version: bool,
    _suscripciones: [Subscription; 3],
    _medir: Task<()>,
    _buscar_version: Task<()>,
}

impl Vista {
    pub fn nueva(gestor: Arc<Gestor>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let buscador = cx.new(|cx| InputState::new(window, cx).placeholder("Search services"));
        let suscripciones = [
            cx.observe_window_appearance(window, |_, window, cx| {
                Theme::sync_system_appearance(Some(window), cx);
            }),
            // Mientras la ventana estaba atrás pudieron instalar o quitar programas.
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() && this.tarea == Tarea::Ninguna {
                    this.leer();
                    cx.notify();
                }
            }),
            cx.subscribe(&buscador, |_, _, evento: &InputEvent, cx| {
                if matches!(evento, InputEvent::Change) {
                    cx.notify();
                }
            }),
        ];
        let medir = cx.spawn_in(window, async move |this, cx| {
            loop {
                // Atrás de otra ventana no se mide: nadie mira.
                let datos = this.update_in(cx, |this, window, _| {
                    let mirar = window.is_window_active() || this.medida.piezas.is_empty();
                    mirar.then(|| (this.catalogo.clone(), this.estado.clone()))
                });
                let (catalogo, estado) = match datos {
                    Ok(Some(datos)) => datos,
                    Ok(None) => {
                        cx.background_executor().timer(MEDIR_CADA).await;
                        continue;
                    }
                    Err(_) => return,
                };
                let medida = cx.background_spawn(async move { medir(&catalogo, &estado) }).await;
                let sigue = this.update(cx, |this, cx| {
                    if let Ok(medida) = medida {
                        this.medida = medida;
                        cx.notify();
                    }
                });
                if sigue.is_err() {
                    return;
                }
                cx.background_executor().timer(MEDIR_CADA).await;
            }
        });

        let buscar_version = cx.spawn(async move |this, cx| {
            cx.background_spawn(async { actualizacion::limpiar() }).await;
            loop {
                // Sin conexión no se avisa: nadie lo pidió.
                if let Ok(nueva) = cx.background_spawn(async { actualizacion::buscar() }).await
                    && this
                        .update(cx, |this, cx| {
                            this.nueva = nueva;
                            cx.notify();
                        })
                        .is_err()
                {
                    return;
                }
                cx.background_executor().timer(BUSCAR_VERSION_CADA).await;
            }
        });

        let catalogo = Arc::new(gestor.catalogo());
        let primera = catalogo.piezas[0].id.clone();
        let mut vista = Self {
            gestor,
            catalogo,
            instalados: HashMap::new(),
            estado: Estado::default(),
            arranque: Vec::new(),
            problemas: HashMap::new(),
            sin_estado: None,
            elegidos: HashMap::new(),
            medida: Medida::default(),
            pagina: Pagina::Pieza(primera),
            buscador,
            filtro: Filtro::EnUso,
            detalles: HashMap::new(),
            marcados: HashSet::new(),
            tarea: Tarea::Ninguna,
            nueva: None,
            buscando_version: false,
            _suscripciones: suscripciones,
            _medir: medir,
            _buscar_version: buscar_version,
        };
        vista.leer();
        vista
    }

    fn leer(&mut self) {
        self.catalogo = Arc::new(self.gestor.catalogo());
        self.instalados = self
            .catalogo
            .conectores
            .iter()
            .map(|c| (c.id.clone(), c.detectar().is_some()))
            .collect();
        (self.estado, self.sin_estado) = match self.gestor.estado() {
            Ok(estado) => (estado, None),
            Err(error) => {
                (Estado::default(), Some(format!("Couldn't read the saved state: {error}")))
            }
        };
        self.arranque = self.gestor.arranque().unwrap_or_default();

        self.problemas.clear();
        for (id, activo) in &self.estado.activos {
            let problema = match self.gestor.problema(activo) {
                Ok(problema) => problema,
                Err(error) => Some(format!("Couldn't check this part: {error}")),
            };
            self.problemas.extend(problema.map(|p| (id.clone(), p)));
        }

        for pieza in &self.catalogo.piezas {
            let en_uso = self.estado.activos.get(&pieza.id).and_then(|a| a.programa.as_ref());
            if let Some(programa) = en_uso {
                self.elegidos.insert(pieza.id.clone(), programa.conector.clone());
            }
            let sirve = |id: &String| self.instalados.get(id) == Some(&true);
            if self.elegidos.get(&pieza.id).is_some_and(sirve) {
                continue;
            }
            self.elegidos.remove(&pieza.id);
            // Sin funciones, el programa es opcional: no se elige uno sin que lo pidan.
            if !pieza.funciones.is_empty() {
                let primero = self.programas(pieza).find(|c| sirve(&c.id)).map(|c| c.id.clone());
                self.elegidos.extend(primero.map(|id| (pieza.id.clone(), id)));
            }
        }
    }

    fn programas<'a>(&'a self, pieza: &'a Pieza) -> impl Iterator<Item = &'a Conector> {
        self.catalogo.conectores.iter().filter(|c| c.pieza == pieza.id)
    }

    fn elegido(&self, pieza: &Pieza) -> Option<&Conector> {
        self.catalogo.conector(self.elegidos.get(&pieza.id)?)
    }

    fn activo(&self, pieza: &Pieza) -> Option<&Activo> {
        self.estado.activos.get(&pieza.id)
    }

    fn opciones(&self, pieza: &Pieza) -> Opciones {
        self.activo(pieza).map(Activo::opciones).unwrap_or_default()
    }

    fn libre(&self) -> bool {
        self.tarea == Tarea::Ninguna
    }

    /// Si Windows lo tiene de verdad apagado y deshabilitado por Brickslap.
    fn servicio_apagado(&self, servicio: &Servicio) -> bool {
        let gestionado = self
            .estado
            .activos
            .values()
            .any(|a| a.servicios.iter().any(|s| s.nombre == servicio.nombre));
        if !gestionado || servicio.pid != 0 {
            return false;
        }
        let inicio = self.detalles.get(&servicio.nombre).map(|d| d.inicio);
        matches!(inicio, Some(Inicio::Deshabilitado) | None)
    }

    /// Hace `trabajo` fuera del hilo de la interfaz, vuelve a leer todo y avisa si falló.
    fn hacer(
        &mut self,
        tarea: Tarea,
        window: &mut Window,
        cx: &mut Context<Self>,
        trabajo: impl FnOnce(&Gestor) -> io::Result<()> + Send + 'static,
        al_terminar: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if !self.libre() {
            return;
        }
        self.tarea = tarea;
        cx.notify();
        let gestor = self.gestor.clone();
        cx.spawn_in(window, async move |this, cx| {
            let resultado = cx.background_spawn(async move { trabajo(&gestor) }).await;
            this.update_in(cx, |this, window, cx| {
                this.tarea = Tarea::Ninguna;
                this.leer();
                this.leer_detalles(cx);
                cx.notify();
                match resultado {
                    Ok(()) => al_terminar(this, window, cx),
                    Err(error) => avisar_error(error, window, cx),
                }
            })
        })
        .detach_and_log_err(cx);
    }

    fn pedido(&self, pieza: &Pieza, opciones: Opciones) -> Pedido {
        // Si solo se apaga una pieza con funciones, su programa no participa.
        let hace_falta = pieza.funciones.is_empty() || !opciones.funciones.is_empty();
        let conector = self.elegido(pieza).filter(|_| hace_falta).cloned();
        Pedido { pieza: pieza.clone(), conector, opciones }
    }

    /// Aplica, preguntando antes si alguna pieza lo pide y todavía no estaba reemplazada.
    fn aplicar(&mut self, pedidos: Vec<Pedido>, window: &mut Window, cx: &mut Context<Self>) {
        let delicada = pedidos.iter().find(|p| {
            let nueva = !p.opciones.funciones.is_subset(&self.opciones(&p.pieza).funciones);
            nueva && !p.pieza.confirmar.is_empty()
        });
        let Some(delicada) = delicada else {
            return self.revisar(pedidos, window, cx);
        };
        let titulo = format!("Replace {}?", delicada.pieza.original);
        let texto = delicada.pieza.confirmar.clone();
        preguntar(titulo, texto, "Replace", window, cx, move |this, window, cx| {
            this.revisar(pedidos, window, cx);
        });
    }

    /// Calcula lo que cambiaría y, si pide administrador, lo muestra antes del aviso de Windows.
    fn revisar(&mut self, pedidos: Vec<Pedido>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.libre() {
            return;
        }
        self.tarea = Tarea::Cambiando;
        cx.notify();
        let gestor = self.gestor.clone();
        let para_calcular = pedidos.clone();
        cx.spawn_in(window, async move |this, cx| {
            let previa =
                cx.background_spawn(async move { gestor.vista_previa(&para_calcular) }).await;
            this.update_in(cx, |this, window, cx| {
                this.tarea = Tarea::Ninguna;
                cx.notify();
                match previa {
                    Ok(previa) if previa.pide_permiso && !previa.cambios.is_empty() => {
                        this.pedir_previa(
                            previa,
                            "Apply changes",
                            window,
                            cx,
                            move |this, window, cx| {
                                this.confirmado(pedidos, window, cx);
                            },
                        );
                    }
                    Ok(_) => this.confirmado(pedidos, window, cx),
                    Err(error) => avisar_error(error, window, cx),
                }
            })
        })
        .detach_and_log_err(cx);
    }

    fn pedir_previa(
        &mut self,
        previa: VistaPrevia,
        aceptar: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
        seguir: impl FnOnce(&mut Vista, &mut Window, &mut Context<Vista>) + 'static,
    ) {
        let vista = cx.weak_entity();
        let seguir = Rc::new(RefCell::new(Some(seguir)));
        let cambios = previa.cambios;
        window.open_alert_dialog(cx, move |alerta, _, _| {
            let (vista, seguir) = (vista.clone(), seguir.clone());
            let lista = v_flex().w_full().gap_1().max_h(px(300.)).overflow_y_scrollbar().children(
                cambios.iter().map(|linea| div().w_full().min_w_0().text_sm().child(linea.clone())),
            );
            alerta
                .confirm()
                .title("Review these changes")
                .description(
                    v_flex()
                        .w_full()
                        .gap_2()
                        .child(
                            div()
                                .text_sm()
                                .child("Windows will ask for administrator permission once."),
                        )
                        .child(lista),
                )
                .ok_text(aceptar)
                .ok_variant(ButtonVariant::Primary)
                .cancel_text("Cancel")
                .width(px(600.))
                .on_ok(move |_, window, cx| {
                    if let Some(seguir) = seguir.borrow_mut().take() {
                        let _ = vista.update(cx, |this, cx| seguir(this, window, cx));
                    }
                    true
                })
        });
    }

    fn confirmado(&mut self, pedidos: Vec<Pedido>, window: &mut Window, cx: &mut Context<Self>) {
        self.hacer(Tarea::Cambiando, window, cx, move |g| g.aplicar(&pedidos), |_, _, _| {});
    }

    fn usar(
        &mut self,
        pieza: &Pieza,
        opciones: Opciones,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.aplicar(vec![self.pedido(pieza, opciones)], window, cx);
    }

    fn restaurar(&mut self, piezas: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.libre() {
            return;
        }
        self.tarea = Tarea::Cambiando;
        cx.notify();
        let gestor = self.gestor.clone();
        let para_calcular = piezas.clone();
        cx.spawn_in(window, async move |this, cx| {
            let previa = cx
                .background_spawn(async move { gestor.vista_previa_restaurar(&para_calcular) })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.tarea = Tarea::Ninguna;
                cx.notify();
                match previa {
                    Ok(previa) if previa.pide_permiso && !previa.cambios.is_empty() => {
                        this.pedir_previa(
                            previa,
                            "Back to Windows",
                            window,
                            cx,
                            move |this, window, cx| {
                                this.restaurar_ahora(piezas, window, cx);
                            },
                        );
                    }
                    Ok(_) => this.restaurar_ahora(piezas, window, cx),
                    Err(error) => avisar_error(error, window, cx),
                }
            })
        })
        .detach_and_log_err(cx);
    }

    fn restaurar_ahora(
        &mut self,
        piezas: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.hacer(
            Tarea::Cambiando,
            window,
            cx,
            move |gestor| gestor.restaurar(&piezas),
            |_, window, cx| {
                let aviso = Notification::success("Everything is back to how Windows ships it.");
                window.push_notification(aviso, cx);
            },
        );
    }

    fn restaurar_todo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.libre() {
            return;
        }
        self.tarea = Tarea::Cambiando;
        cx.notify();
        let gestor = self.gestor.clone();
        cx.spawn_in(window, async move |this, cx| {
            let previa = cx.background_spawn(async move { gestor.vista_previa_todo() }).await;
            this.update_in(cx, |this, window, cx| {
                this.tarea = Tarea::Ninguna;
                cx.notify();
                match previa {
                    Ok(previa) if previa.pide_permiso && !previa.cambios.is_empty() => {
                        this.pedir_previa(previa, "Restore all", window, cx, |this, window, cx| {
                            this.restaurar_todo_ahora(window, cx);
                        });
                    }
                    Ok(_) => this.restaurar_todo_ahora(window, cx),
                    Err(error) => avisar_error(error, window, cx),
                }
            })
        })
        .detach_and_log_err(cx);
    }

    fn restaurar_todo_ahora(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hacer(
            Tarea::Cambiando,
            window,
            cx,
            |gestor| gestor.restaurar_todo(),
            |_, window, cx| {
                let aviso = Notification::success("Everything is back to how Windows ships it.");
                window.push_notification(aviso, cx);
            },
        );
    }

    /// Apaga o vuelve a encender una app de inicio.
    fn cambiar_arranque(
        &mut self,
        app: Arranque,
        activo: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let clave = app.clave.clone();
        self.hacer(
            Tarea::Cambiando,
            window,
            cx,
            move |gestor| gestor.cambiar_arranque(&clave, activo),
            |_, _, _| {},
        );
    }

    /// `None`: sin reemplazo.
    fn elegir(
        &mut self,
        pieza: &Pieza,
        conector: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.libre() || self.elegidos.get(&pieza.id) == conector.as_ref() {
            return;
        }
        match conector {
            Some(id) => self.elegidos.insert(pieza.id.clone(), id),
            None => self.elegidos.remove(&pieza.id),
        };
        if self.activo(pieza).is_some() {
            self.usar(pieza, self.opciones(pieza), window, cx);
        }
        cx.notify();
    }

    fn instalar(&mut self, conector: Conector, window: &mut Window, cx: &mut Context<Self>) {
        let mensaje = format!("{} is ready to use.", conector.nombre);
        self.hacer(
            Tarea::Instalando(conector.id.clone()),
            window,
            cx,
            move |_| conector.instalar(),
            move |_, window, cx| window.push_notification(Notification::success(mensaje), cx),
        );
    }

    /// Pide un .exe de Windows para poder reemplazarlo por otro programa.
    fn buscar_aplicacion(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pedido = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose the Windows program to replace".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Some(ruta) = pedido.await??.and_then(|rutas| rutas.into_iter().next()) else {
                return Ok(());
            };
            this.update_in(cx, |this, window, cx| match this.gestor.agregar_aplicacion(&ruta) {
                Ok(id) => {
                    this.leer();
                    this.pagina = Pagina::Pieza(id);
                    cx.notify();
                }
                Err(error) => avisar_error(error, window, cx),
            })
        })
        .detach_and_log_err(cx);
    }

    fn buscar_programa(&mut self, pieza: Pieza, window: &mut Window, cx: &mut Context<Self>) {
        let pedido = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Use this program".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Some(ruta) = pedido.await??.and_then(|rutas| rutas.into_iter().next()) else {
                return Ok(());
            };
            this.update_in(cx, |this, window, cx| {
                match this.gestor.agregar_programa(&pieza, &ruta) {
                    Ok(id) => {
                        this.leer();
                        this.elegir(&pieza, Some(id), window, cx);
                        cx.notify();
                    }
                    Err(error) => avisar_error(error, window, cx),
                }
            })
        })
        .detach_and_log_err(cx);
    }

    /// Abre la página de un servicio, donde se le puede poner un reemplazo.
    fn abrir_servicio(&mut self, nombre: &str, window: &mut Window, cx: &mut Context<Self>) {
        let servicio = self.medida.servicios.iter().map(|(s, _)| s).find(|s| s.nombre == nombre);
        match servicio.map(|s| self.gestor.agregar_servicio(s)) {
            Some(Ok(id)) => {
                self.leer();
                self.pagina = Pagina::Pieza(id);
            }
            Some(Err(error)) => avisar_error(error, window, cx),
            None => {}
        }
        cx.notify();
    }

    fn leer_detalles(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let detalles = cx.background_spawn(async { sistema::detalles() }).await?;
            this.update(cx, |this, cx| {
                this.detalles = detalles;
                cx.notify();
            })
        })
        .detach_and_log_err(cx);
    }

    fn apagar_marcados(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // En el orden de la lista, para que el plan no cambie de una vez a otra.
        let todos = self.medida.servicios.iter().map(|(s, _)| s);
        let marcados: Vec<String> = todos
            .clone()
            .filter(|s| self.marcados.contains(&s.nombre) && !self.servicio_apagado(s))
            .map(|s| s.nombre.clone())
            .collect();
        let plan = match self.gestor.planear_apagado(&marcados) {
            Ok(plan) => plan,
            Err(error) => return avisar_error(error, window, cx),
        };
        let servicios: Vec<Servicio> = plan
            .iter()
            .filter_map(|nombre| todos.clone().find(|s| s.nombre == *nombre).cloned())
            .collect();
        let sumados: Vec<_> = servicios
            .iter()
            .filter(|s| !marcados.contains(&s.nombre))
            .map(|s| s.visible.clone())
            .collect();
        let avisos: Vec<_> = servicios
            .iter()
            .filter_map(|s| {
                sistema::motivo(&s.nombre).map(|motivo| format!("{} ({motivo})", s.visible))
            })
            .collect();
        if sumados.is_empty() && avisos.is_empty() {
            return self.apagar_servicios(servicios, window, cx);
        }
        let mut texto = String::new();
        if !sumados.is_empty() {
            texto.push_str(&format!(
                "These depend on the ones you selected and will be turned off too: {}.",
                sumados.join(", ")
            ));
        }
        if !avisos.is_empty() {
            if !texto.is_empty() {
                texto.push_str("\n\n");
            }
            texto.push_str(
                "Windows needs these to work, and your PC may misbehave until you restart: ",
            );
            texto.push_str(&avisos.join("; "));
            texto.push('.');
        }
        let titulo = match avisos.is_empty() {
            true => "Turn off dependent services too?",
            false => "Turn off services Windows needs?",
        };
        preguntar(titulo, texto, "Turn off all", window, cx, move |this, window, cx| {
            this.apagar_servicios(servicios, window, cx)
        });
    }

    fn apagar_servicios(
        &mut self,
        servicios: Vec<Servicio>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let total = servicios.len();
        let negados = Arc::new(Mutex::new(Vec::new()));
        let salida = negados.clone();
        self.hacer(
            Tarea::Cambiando,
            window,
            cx,
            move |gestor| {
                *salida.lock().unwrap() = gestor.apagar_servicios(&servicios)?;
                Ok(())
            },
            move |this, window, cx| {
                this.marcados.clear();
                let negados = negados.lock().unwrap().clone();
                let lista = negados.join(", ");
                let extra = match negados.iter().any(|n| n.eq_ignore_ascii_case("WinDefend")) {
                    true => {
                        " Microsoft Defender has tamper protection; turn it off in Windows \
                         Security."
                    }
                    false => "",
                };
                let aviso = match (negados.is_empty(), negados.len() == total) {
                    (true, _) => Notification::success("Done. They'll stay off."),
                    (false, true) => {
                        Notification::warning(format!("Windows wouldn't turn off: {lista}.{extra}"))
                    }
                    (false, false) => Notification::warning(format!(
                        "Windows wouldn't turn off: {lista}.{extra} The rest are off."
                    )),
                };
                window.push_notification(aviso, cx);
            },
        );
    }

    fn encender_marcados(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let apagados: Vec<String> = self
            .medida
            .servicios
            .iter()
            .filter(|(s, _)| self.marcados.contains(&s.nombre) && self.servicio_apagado(s))
            .map(|(s, _)| s.nombre.clone())
            .collect();
        let piezas: Vec<String> = self
            .estado
            .activos
            .iter()
            .filter(|(_, activo)| activo.servicios.iter().any(|s| apagados.contains(&s.nombre)))
            .map(|(id, _)| id.clone())
            .collect();
        self.marcados.clear();
        self.restaurar(piezas, window, cx);
    }

    /// Borra un archivo del usuario: una pieza o un programa de la lista.
    fn quitar(&mut self, archivo: &std::path::Path, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(error) = std::fs::remove_file(archivo) {
            avisar_error(error, window, cx);
        }
        self.leer();
        cx.notify();
    }

    fn buscar_version(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.buscando_version = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let resultado = cx.background_spawn(async { actualizacion::buscar() }).await;
            this.update_in(cx, |this, window, cx| {
                this.buscando_version = false;
                cx.notify();
                match resultado {
                    Ok(Some(nueva)) => this.nueva = Some(nueva),
                    Ok(None) => {
                        let aviso = Notification::success("You have the latest version.");
                        window.push_notification(aviso, cx);
                    }
                    Err(error) => avisar_error(error, window, cx),
                }
            })
        })
        .detach_and_log_err(cx);
    }

    fn actualizar(&mut self, nueva: Nueva, window: &mut Window, cx: &mut Context<Self>) {
        self.hacer(
            Tarea::Actualizando,
            window,
            cx,
            move |_| actualizacion::instalar(&nueva),
            |_, window, cx| match actualizacion::reabrir() {
                Ok(()) => cx.quit(),
                Err(error) => avisar_error(error, window, cx),
            },
        );
    }

    /// La versión que corre o, si hay una más nueva, el botón para pasar a ella.
    fn version(&self, cx: &mut Context<Self>) -> AnyElement {
        if let Some(nueva) = self.nueva.clone() {
            let actualizando = self.tarea == Tarea::Actualizando;
            return Button::new("actualizar")
                .w_full()
                .primary()
                .icon(IconName::Download)
                .label(match actualizando {
                    true => "Updating…".to_owned(),
                    false => format!("Update to {}", nueva.version),
                })
                .loading(actualizando)
                .disabled(!self.libre())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.actualizar(nueva.clone(), window, cx);
                }))
                .into_any_element();
        }
        h_flex()
            .pl_2()
            .justify_between()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(format!("v{}", actualizacion::VERSION))
            .child(
                Button::new("buscar-version")
                    .xsmall()
                    .ghost()
                    .label("Check for updates")
                    .loading(self.buscando_version)
                    .disabled(self.buscando_version)
                    .on_click(cx.listener(|this, _, window, cx| this.buscar_version(window, cx))),
            )
            .into_any_element()
    }

    fn barra(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let piezas: Vec<_> = self
            .catalogo
            .piezas
            .iter()
            .filter(|pieza| !pieza.prescindible)
            .filter(|pieza| {
                // Los servicios sueltos viven en su página; acá, solo los que tienen reemplazo.
                !pieza.es_servicio_suelto()
                    || self.activo(pieza).is_some_and(|a| a.programa.is_some())
                    || self.pagina == Pagina::Pieza(pieza.id.clone())
            })
            .map(|pieza| {
                let elegida = self.pagina == Pagina::Pieza(pieza.id.clone());
                let detalle = match (self.activo(pieza), self.medida.piezas.get(&pieza.id)) {
                    _ if self.problemas.contains_key(&pieza.id) => "Needs attention".into(),
                    (Some(a), _) if a.apagada && a.programa.is_none() => "Off".into(),
                    (Some(_), _) => "Replaced".into(),
                    (None, Some(0) | None) => "Windows default".into(),
                    (None, Some(&bytes)) => format!("Windows default · {}", megas(bytes)),
                };
                let color = match self.activo(pieza) {
                    _ if self.problemas.contains_key(&pieza.id) => cx.theme().warning,
                    Some(_) => cx.theme().primary,
                    None => cx.theme().muted_foreground,
                };
                let id = pieza.id.clone();
                Button::new(SharedString::from(format!("pieza-{}", pieza.id)))
                    .ghost()
                    .selected(elegida)
                    .w_full()
                    .h_auto()
                    .px_3()
                    .py_2()
                    .accessibility_label(pieza.nombre.clone())
                    .child(
                        h_flex()
                            .w_full()
                            .gap_3()
                            .text_left()
                            .child(Icon::new(icono(pieza)).text_color(color))
                            .child(textos(pieza.nombre.clone(), detalle, cx)),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.pagina = Pagina::Pieza(id.clone());
                        cx.notify();
                    }))
            })
            .collect();

        v_flex()
            .flex_none()
            .w(px(248.))
            .h_full()
            .bg(cx.theme().sidebar)
            .border_r_1()
            .border_color(cx.theme().sidebar_border)
            .child(
                div().flex_1().min_h_0().child(
                    v_flex().size_full().overflow_y_scrollbar().p_2().gap_1().children(piezas),
                ),
            )
            .child(
                v_flex()
                    .flex_none()
                    .p_2()
                    .gap_2()
                    .child(
                        Button::new("limpieza")
                            .w_full()
                            .outline()
                            .selected(self.pagina == Pagina::Limpieza)
                            .icon(IconName::Sparkles)
                            .label("Cleanup")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.pagina = Pagina::Limpieza;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("servicios")
                            .selected(self.pagina == Pagina::Servicios)
                            .w_full()
                            .outline()
                            .icon(IconName::Settings2)
                            .label("Services")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.pagina = Pagina::Servicios;
                                this.leer_detalles(cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("inicio")
                            .selected(self.pagina == Pagina::Inicio)
                            .w_full()
                            .outline()
                            .icon(IconName::Rocket)
                            .label("Startup apps")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.pagina = Pagina::Inicio;
                                this.leer();
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("otro-exe")
                            .w_full()
                            .outline()
                            .icon(IconName::Plus)
                            .label("Replace a program…")
                            .disabled(!self.libre())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.buscar_aplicacion(window, cx);
                            })),
                    )
                    .child(self.version(cx)),
            )
    }

    fn encabezado(&self, pieza: &Pieza, cx: &mut Context<Self>) -> impl IntoElement {
        let activo = self.activo(pieza);
        let (etiqueta, texto) = match activo {
            _ if self.problemas.contains_key(&pieza.id) => {
                (Tag::warning().outline(), "Needs attention")
            }
            Some(a) if a.apagada && a.programa.is_none() => (Tag::success().outline(), "Off"),
            Some(_) => (Tag::success().outline(), "Replaced"),
            None => (Tag::secondary(), "Windows default"),
        };
        h_flex()
            .items_start()
            .gap_3()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(div().text_2xl().font_semibold().child(pieza.nombre.clone()))
                    .child(
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child(pieza.descripcion.clone()),
                    ),
            )
            .child(etiqueta.rounded_full().flex_none().child(texto))
            .when_some(pieza.archivo.clone(), |d, archivo| {
                d.child(
                    Button::new("quitar-pieza")
                        .small()
                        .ghost()
                        .icon(IconName::Trash)
                        .tooltip(if activo.is_some() { "In use" } else { "Remove from the list" })
                        .accessibility_label("Remove this part from the list")
                        .disabled(activo.is_some() || !self.libre())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.pagina = Pagina::Pieza(this.catalogo.piezas[0].id.clone());
                            this.quitar(&archivo, window, cx);
                        })),
                )
            })
    }

    fn encastre(&self, datos: &Pieza, cx: &App) -> impl IntoElement {
        let opciones = self.opciones(datos);
        let activo = self.activo(datos);
        let nombres = |puestas: bool| -> Vec<&str> {
            datos
                .funciones
                .iter()
                .filter(|f| opciones.funciones.contains(&f.id) == puestas)
                .map(|f| f.nombre.as_str())
                .collect()
        };
        let con_memoria = |texto: String, bytes: Option<&usize>| match bytes {
            Some(&bytes) if bytes > 0 => format!("{texto} · {}", megas(bytes)),
            _ => texto,
        };

        let usa = self.medida.piezas.get(&datos.id);
        let (sirve, detalle) = match (opciones.apagada, nombres(false)) {
            (true, _) => (false, con_memoria("Off".into(), usa)),
            (false, f) if f.is_empty() && !datos.funciones.is_empty() => {
                (false, con_memoria("Not used".into(), usa))
            }
            (false, f) if f.is_empty() => (true, con_memoria("In use".into(), usa)),
            (false, f) if f.len() == datos.funciones.len() => {
                (true, con_memoria("In use".into(), usa))
            }
            (false, f) => (true, con_memoria(f.join(", "), usa)),
        };
        let programa = activo.and_then(|a| a.programa.as_ref());
        let (nombre, atiende) = match (programa, self.elegido(datos)) {
            (Some(programa), _) => {
                let texto = match nombres(true) {
                    f if f.is_empty() || f.len() == datos.funciones.len() => "In use".to_owned(),
                    f => f.join(", "),
                };
                (programa.nombre.clone(), con_memoria(texto, self.medida.programas.get(&datos.id)))
            }
            (None, Some(conector)) => (conector.nombre.clone(), "Not used".into()),
            (None, None) if datos.funciones.is_empty() => {
                ("No replacement".into(), "Optional".into())
            }
            (None, None) => ("Choose a program".into(), "Not used".into()),
        };

        h_flex()
            .child(pieza(icono(datos), datos.original.clone(), detalle, sirve, cx))
            .child(union(programa.is_some(), cx))
            .child(pieza(IconName::Blocks, nombre, atiende, programa.is_some(), cx))
    }

    fn aviso(&self, problema: &str, pieza: &Pieza, cx: &mut Context<Self>) -> impl IntoElement {
        // Sin el programa instalado no hay qué volver a aplicar: solo queda volver a Windows.
        let reparable = self.activo(pieza).is_some_and(|activo| {
            activo.programa.as_ref().is_none_or(|p| conector::existe(&p.ruta))
        });
        h_flex()
            .gap_3()
            .p_3()
            .rounded(cx.theme().radius_lg)
            .border_1()
            .border_color(cx.theme().warning)
            .child(Icon::new(IconName::TriangleAlert).text_color(cx.theme().warning))
            .child(div().flex_1().min_w_0().child(problema.to_owned()))
            .when(reparable, |d| {
                let pieza = pieza.clone();
                d.child(
                    Button::new("reparar")
                        .small()
                        .primary()
                        .label("Repair")
                        .disabled(!self.libre())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.usar(&pieza, this.opciones(&pieza), window, cx);
                        })),
                )
            })
    }

    /// Una fila que se elige: un programa, o ninguno.
    fn opcion_de_programa(
        &self,
        clave: String,
        nombre: &str,
        detalle: String,
        conector: Option<String>,
        pieza: &Pieza,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let elegido = self.elegidos.get(&pieza.id) == conector.as_ref();
        let instalado = conector.as_ref().is_none_or(|id| self.instalados.get(id) == Some(&true));
        let habilitado = instalado && self.libre();
        let elegir = {
            let pieza = pieza.clone();
            move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                this.elegir(&pieza, conector.clone(), window, cx);
            }
        };
        fila()
            .id(SharedString::from(format!("fila-{clave}")))
            .when(habilitado, |d| {
                let elegir = elegir.clone();
                d.hover(|s| s.bg(cx.theme().accent))
                    .on_click(cx.listener(move |this, _, window, cx| elegir(this, window, cx)))
            })
            .child(
                Radio::new(SharedString::from(format!("elegir-{clave}")))
                    .accessibility_label(nombre.to_owned())
                    .checked(elegido)
                    .disabled(!habilitado)
                    .on_change(cx.listener(move |this, _, window, cx| elegir(this, window, cx))),
            )
            .child(textos(nombre.to_owned(), detalle, cx))
    }

    fn programa(
        &self,
        conector: &Conector,
        pieza: &Pieza,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let Conector { id, nombre, descripcion, sitio, winget, archivo, programa, .. } = conector;
        let en_uso = self
            .activo(pieza)
            .and_then(|a| a.programa.as_ref())
            .is_some_and(|programa| programa.conector == *id);
        let instalado = self.instalados.get(id) == Some(&true);
        let detalle = match descripcion.is_empty() {
            true => programa.first().cloned().unwrap_or_default(),
            false => descripcion.clone(),
        };
        let clave = |parte: &str| SharedString::from(format!("{parte}-{id}"));

        self.opcion_de_programa(id.clone(), nombre, detalle, Some(id.clone()), pieza, cx)
            .when_some(sitio.clone(), |d, sitio| {
                d.child(
                    Button::new(clave("sitio"))
                        .small()
                        .ghost()
                        .icon(IconName::ExternalLink)
                        .tooltip("Visit website")
                        .accessibility_label(format!("{nombre} website"))
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            cx.open_url(&sitio);
                        }),
                )
            })
            .when(instalado && archivo.is_none(), |d| {
                d.child(Tag::secondary().rounded_full().child("Installed"))
            })
            .when(!instalado && winget.is_none(), |d| {
                d.child(Tag::warning().outline().rounded_full().child("Not found"))
            })
            .when(!instalado && winget.is_some(), |d| {
                let instalando = self.tarea == Tarea::Instalando(id.clone());
                let conector = conector.clone();
                d.child(
                    Button::new(clave("instalar"))
                        .small()
                        .primary()
                        .icon(IconName::Download)
                        .label(if instalando { "Installing…" } else { "Install" })
                        .loading(instalando)
                        .disabled(!self.libre())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.instalar(conector.clone(), window, cx);
                        })),
                )
            })
            .when_some(archivo.clone(), |d, archivo| {
                d.child(
                    Button::new(clave("quitar"))
                        .small()
                        .ghost()
                        .icon(IconName::Trash)
                        .tooltip(if en_uso { "In use" } else { "Remove from the list" })
                        .accessibility_label(format!("Remove {nombre} from the list"))
                        .disabled(en_uso || !self.libre())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.quitar(&archivo, window, cx);
                        })),
                )
            })
    }

    fn seccion_programas(&self, pieza: &Pieza, cx: &mut Context<Self>) -> impl IntoElement {
        let mut filas = Vec::new();
        if pieza.funciones.is_empty() {
            let detalle = "Just turn it off. Nothing takes its place.".to_owned();
            let ninguno = self.opcion_de_programa(
                "ninguno".into(),
                "No replacement",
                detalle,
                None,
                pieza,
                cx,
            );
            filas.push(ninguno.into_any_element());
        }
        for conector in self.programas(pieza) {
            filas.push(self.programa(conector, pieza, cx).into_any_element());
        }
        let datos = pieza.clone();
        let otro = h_flex().px_2().py_2().child(
            Button::new("otro-programa")
                .ghost()
                .small()
                .icon(IconName::Plus)
                .label("Use another program…")
                .disabled(!self.libre())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.buscar_programa(datos.clone(), window, cx);
                })),
        );
        filas.push(otro.into_any_element());
        seccion("Replacement", filas, cx)
    }

    fn seccion_funciones(&self, pieza: &Pieza, cx: &mut Context<Self>) -> impl IntoElement {
        let opciones = self.opciones(pieza);
        let filas: Vec<_> = pieza
            .funciones
            .iter()
            .map(|funcion| {
                let icono = match funcion.accion {
                    Accion::Carpetas => IconName::FolderOpen,
                    Accion::Icono => IconName::MousePointerClick,
                    Accion::WinE => IconName::Keyboard,
                    Accion::Escritorio => IconName::Monitor,
                    Accion::Barra => IconName::PanelBottom,
                    Accion::Ejecutable => IconName::Activity,
                };
                let (pieza, id) = (pieza.clone(), funcion.id.clone());
                fila()
                    .child(Icon::new(icono).text_color(cx.theme().muted_foreground))
                    .child(textos(funcion.nombre.clone(), funcion.detalle.clone(), cx))
                    .child(
                        Switch::new(SharedString::from(id.clone()))
                            .accessibility_label(funcion.nombre.clone())
                            .checked(opciones.funciones.contains(&id))
                            .disabled(self.elegido(&pieza).is_none() || !self.libre())
                            .on_change(cx.listener(move |this, valor: &bool, window, cx| {
                                let mut opciones = this.opciones(&pieza);
                                match valor {
                                    true => opciones.funciones.insert(id.clone()),
                                    false => opciones.funciones.remove(&id),
                                };
                                this.usar(&pieza, opciones, window, cx);
                            })),
                    )
                    .into_any_element()
            })
            .collect();
        seccion("What it replaces", filas, cx)
    }

    fn seccion_recursos(&self, pieza: &Pieza, cx: &mut Context<Self>) -> impl IntoElement {
        let mut filas = Vec::new();
        if pieza.se_apaga() {
            let mut partes: Vec<String> =
                pieza.servicios.iter().chain(&pieza.procesos).cloned().collect();
            if !pieza.tareas.is_empty() {
                partes.push(format!("{} scheduled tasks", pieza.tareas.len()));
            }
            let partes = match partes.is_empty() {
                true => "With a Windows policy".to_owned(),
                false => partes.join(", "),
            };
            let apagada = self.opciones(pieza).apagada;
            let memoria = match (self.activo(pieza), self.medida.piezas.get(&pieza.id)) {
                (Some(a), Some(&ahora)) if apagada => {
                    format!("Before {} · now {}", megas(a.memoria_antes), megas(ahora))
                }
                (_, Some(&bytes)) => format!("Using {} now", megas(bytes)),
                _ => String::new(),
            };
            let datos = pieza.clone();
            filas.push(
                fila()
                    .child(Icon::new(IconName::Power).text_color(cx.theme().muted_foreground))
                    .child(textos(format!("Turn off {}", pieza.original), partes, cx))
                    .child(
                        div()
                            .flex_none()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(memoria),
                    )
                    .child(
                        Switch::new("apagar")
                            .accessibility_label(format!("Turn off {}", pieza.original))
                            .checked(apagada)
                            .disabled(!self.libre())
                            .on_change(cx.listener(move |this, valor: &bool, window, cx| {
                                let opciones =
                                    Opciones { apagada: *valor, ..this.opciones(&datos) };
                                this.usar(&datos, opciones, window, cx);
                            })),
                    )
                    .into_any_element(),
            );
        }
        let permiso = "Windows will ask for administrator permission for this change.";
        let notas = [pieza.nota.as_str(), if pieza.pide_permiso() { permiso } else { "" }];
        filas.extend(notas.into_iter().filter(|nota| !nota.is_empty()).map(|nota| {
            h_flex()
                .items_start()
                .px_4()
                .py_3()
                .gap_3()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(Icon::new(IconName::Info).mt(px(2.)))
                .child(div().flex_1().min_w_0().child(nota.to_owned()))
                .into_any_element()
        }));
        seccion("Resources", filas, cx)
    }

    fn pagina_pieza(&self, pieza: &Pieza, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let problema = self.problemas.get(&pieza.id).cloned();
        let mut partes = vec![self.encabezado(pieza, cx).into_any_element()];
        partes.extend(problema.map(|p| self.aviso(&p, pieza, cx).into_any_element()));
        if self.activo(pieza).is_some_and(Activo::falta_reiniciar) {
            partes.push(aviso_de_reinicio(cx).into_any_element());
        }
        partes.push(self.encastre(pieza, cx).into_any_element());
        partes.push(self.seccion_programas(pieza, cx).into_any_element());
        if !pieza.funciones.is_empty() {
            partes.push(self.seccion_funciones(pieza, cx).into_any_element());
        }
        partes.push(self.seccion_recursos(pieza, cx).into_any_element());
        partes
    }

    fn pagina_limpieza(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let piezas: Vec<&Pieza> = self.catalogo.piezas.iter().filter(|p| p.prescindible).collect();
        let (apagadas, encendidas): (Vec<&Pieza>, Vec<&Pieza>) =
            piezas.iter().partition(|p| self.opciones(p).apagada);
        let usan: usize = encendidas.iter().filter_map(|p| self.medida.piezas.get(&p.id)).sum();
        let filas: Vec<_> = piezas
            .iter()
            .map(|pieza| {
                let apagada = self.opciones(pieza).apagada;
                let uso = match self.medida.piezas.get(&pieza.id) {
                    Some(&bytes) if bytes > 0 => megas(bytes),
                    _ => String::new(),
                };
                let datos = (*pieza).clone();
                let id = pieza.id.clone();
                fila()
                    .child(Icon::new(icono(pieza)).text_color(cx.theme().muted_foreground))
                    .child(textos(pieza.nombre.clone(), pieza.descripcion.clone(), cx))
                    .child(
                        div()
                            .flex_none()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(uso),
                    )
                    .child(
                        Button::new(SharedString::from(format!("ver-{id}")))
                            .small()
                            .ghost()
                            .label("Details")
                            .accessibility_label(format!("{} details", pieza.nombre))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.pagina = Pagina::Pieza(id.clone());
                                cx.notify();
                            })),
                    )
                    .child(
                        // Encendido es «Windows la usa», como en su propia configuración.
                        Switch::new(SharedString::from(format!("limpiar-{}", pieza.id)))
                            .accessibility_label(pieza.nombre.clone())
                            .checked(!apagada)
                            .disabled(!self.libre())
                            .on_change(cx.listener(move |this, valor: &bool, window, cx| {
                                let opciones =
                                    Opciones { apagada: !*valor, ..this.opciones(&datos) };
                                this.usar(&datos, opciones, window, cx);
                            })),
                    )
                    .into_any_element()
            })
            .collect();

        let a_apagar: Vec<Pieza> = encendidas.into_iter().cloned().collect();
        let a_volver: Vec<String> = apagadas.into_iter().map(|p| p.id.clone()).collect();
        let reiniciar = a_volver
            .iter()
            .filter_map(|id| self.estado.activos.get(id))
            .any(Activo::falta_reiniciar);
        let texto = match usan {
            0 => "Turn off all".to_owned(),
            bytes => format!("Turn off all ({})", megas(bytes)),
        };
        let encabezado = v_flex()
            .gap_4()
            .child(v_flex().gap_1().child(div().text_2xl().font_semibold().child("Cleanup")).child(
                div().text_color(cx.theme().muted_foreground).child(
                    "Parts of Windows hardly anyone misses. Windows asks for permission once, \
                         and they stay off even after you close Brickslap.",
                ),
            ))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("apagar-todo")
                            .primary()
                            .icon(IconName::Power)
                            .label(texto)
                            .disabled(a_apagar.is_empty() || !self.libre())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let pedidos = a_apagar
                                    .iter()
                                    .map(|pieza| {
                                        let opciones =
                                            Opciones { apagada: true, ..this.opciones(pieza) };
                                        this.pedido(pieza, opciones)
                                    })
                                    .collect();
                                this.aplicar(pedidos, window, cx);
                            })),
                    )
                    .when(!a_volver.is_empty(), |d| {
                        d.child(
                            Button::new("volver-todo")
                                .outline()
                                .icon(IconName::Undo2)
                                .label("Turn back on")
                                .disabled(!self.libre())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.restaurar(a_volver.clone(), window, cx);
                                })),
                        )
                    }),
            );
        let mut partes = vec![encabezado.into_any_element()];
        if reiniciar {
            partes.push(aviso_de_reinicio(cx).into_any_element());
        }
        partes.push(lista(filas, cx).into_any_element());
        partes
    }

    fn servicios_a_la_vista(&self, cx: &App) -> (Vec<FilaDeServicio>, [usize; 3]) {
        let busca = self.buscador.read(cx).value().to_lowercase();
        let mut cuentas = [0; 3];
        let mut filas = Vec::new();
        for (servicio, bytes) in &self.medida.servicios {
            let detalle = self.detalles.get(&servicio.nombre);
            let apagado_por = self
                .estado
                .activos
                .iter()
                .find(|(_, a)| a.servicios.iter().any(|s| s.nombre == servicio.nombre))
                .map(|(id, _)| id.clone());
            let corre = servicio.pid != 0;
            let inicio = detalle.map(|d| d.inicio);
            let gestionado = apagado_por.is_some();
            let apagado =
                gestionado && !corre && matches!(inicio, Some(Inicio::Deshabilitado) | None);
            let reencendido = gestionado && !apagado;
            let es = [corre, true, apagado];
            for (cuenta, es) in cuentas.iter_mut().zip(es) {
                *cuenta += usize::from(es);
            }
            let descripcion = detalle.map(|d| d.descripcion.as_str()).unwrap_or_default();
            let motivo = sistema::motivo(&servicio.nombre);
            let coincide =
                [&servicio.nombre, &servicio.visible, descripcion, motivo.unwrap_or_default()]
                    .iter()
                    .any(|texto| texto.to_lowercase().contains(&busca));
            if !es[self.filtro as usize] || !coincide {
                continue;
            }
            let deshabilitado = inicio == Some(Inicio::Deshabilitado);
            let estado = match (corre, bytes, inicio, apagado) {
                (true, 0, _, _) => "Shared process".into(),
                (true, &bytes, _, _) => megas(bytes),
                (false, _, Some(Inicio::Deshabilitado), true) => "Off".into(),
                (false, _, None, true) => "Off".into(),
                (false, _, Some(Inicio::Deshabilitado), false) => "Disabled".into(),
                (false, _, Some(Inicio::Automatico), _) => "Stopped".into(),
                _ => "On demand".into(),
            };
            let razon = match (reencendido, motivo) {
                (true, Some(motivo)) => format!("Windows turned it back on · {motivo}"),
                (true, None) => "Windows turned it back on".to_owned(),
                (false, Some(motivo)) => motivo.to_owned(),
                (false, None) => String::new(),
            };
            let texto = descripcion.replace(['\r', '\n'], " ");
            let descripcion = match (razon.is_empty(), texto.is_empty()) {
                (true, true) => servicio.nombre.clone().into(),
                (true, false) => format!("{} · {}", servicio.nombre, texto).into(),
                (false, true) => format!("{} · {}", razon, servicio.nombre).into(),
                (false, false) => format!("{} · {}", razon, texto).into(),
            };
            let aviso = reencendido || motivo.is_some();
            filas.push(FilaDeServicio {
                descripcion,
                estado: SharedString::from(estado),
                aviso,
                servicio: servicio.clone(),
                apagado_por,
                reencendido,
                deshabilitado,
            });
        }
        (filas, cuentas)
    }

    fn fila_de_servicio(&self, fila: &FilaDeServicio, cx: &mut Context<Self>) -> AnyElement {
        let FilaDeServicio { servicio, aviso, apagado_por, reencendido, .. } = fila;
        let nombre = servicio.nombre.clone();
        let marcable = (apagado_por.is_some() || !fila.deshabilitado) && self.libre();
        let marcar = {
            let nombre = nombre.clone();
            move |this: &mut Self, cx: &mut Context<Self>| {
                if !this.marcados.remove(&nombre) {
                    this.marcados.insert(nombre.clone());
                }
                cx.notify();
            }
        };
        h_flex()
            .id(SharedString::from(format!("servicio-{nombre}")))
            .h(ALTO_DE_SERVICIO)
            .w_full()
            .px_4()
            .gap_3()
            .border_b_1()
            .border_color(cx.theme().border)
            .when(marcable, |d| {
                let marcar = marcar.clone();
                d.hover(|s| s.bg(cx.theme().accent))
                    .on_click(cx.listener(move |this, _, _, cx| marcar(this, cx)))
            })
            .child(
                Checkbox::new(SharedString::from(format!("marcar-{nombre}")))
                    .accessibility_label(servicio.visible.clone())
                    .checked(self.marcados.contains(&nombre))
                    .disabled(!marcable)
                    .on_change(cx.listener(move |this, _, _, cx| {
                        // La fila también se marca con un clic: sin esto contaría dos veces.
                        cx.stop_propagation();
                        marcar(this, cx);
                    })),
            )
            .child(textos(servicio.visible.clone(), fila.descripcion.clone(), cx))
            .when(*aviso, |d| {
                d.child(
                    div()
                        .flex_none()
                        .child(Icon::new(IconName::TriangleAlert).text_color(cx.theme().warning)),
                )
            })
            .child(
                div()
                    .flex_none()
                    .text_sm()
                    .text_color(match (*reencendido, apagado_por.is_some()) {
                        (true, _) => cx.theme().warning,
                        (false, true) => cx.theme().primary,
                        (false, false) => cx.theme().muted_foreground,
                    })
                    .child(fila.estado.clone()),
            )
            .child(
                Button::new(SharedString::from(format!("reemplazar-{nombre}")))
                    .small()
                    .ghost()
                    .icon(IconName::ChevronRight)
                    .tooltip("Details and replacement")
                    .accessibility_label(format!("{} details", servicio.visible))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.abrir_servicio(&nombre, window, cx);
                    })),
            )
            .into_any_element()
    }

    fn pagina_inicio(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let filas: Vec<_> = self
            .arranque
            .iter()
            .map(|app| {
                let app2 = app.clone();
                fila()
                    .child(Icon::new(IconName::Rocket).text_color(cx.theme().muted_foreground))
                    .child(textos(app.nombre.clone(), app.comando.clone(), cx))
                    .child(
                        Switch::new(SharedString::from(format!("arranque-{}", app.clave)))
                            .accessibility_label(app.nombre.clone())
                            .checked(app.activo)
                            .disabled(!self.libre())
                            .on_change(cx.listener(move |this, valor: &bool, window, cx| {
                                this.cambiar_arranque(app2.clone(), *valor, window, cx);
                            })),
                    )
                    .into_any_element()
            })
            .collect();
        let mut partes = vec![v_flex()
            .gap_1()
            .child(div().text_2xl().font_semibold().child("Startup apps"))
            .child(div().text_color(cx.theme().muted_foreground).child(
                "The apps that start by themselves when you sign in. Only your account changes, \
                 and no administrator permission is needed.",
            ))
            .into_any_element()];
        if self.arranque.is_empty() {
            partes.push(
                div()
                    .p_4()
                    .text_color(cx.theme().muted_foreground)
                    .child("No startup apps found.")
                    .into_any_element(),
            );
        } else {
            partes.push(lista(filas, cx).into_any_element());
        }
        partes
    }

    fn pagina_servicios(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (filas, [en_uso, todos, apagados]) = self.servicios_a_la_vista(cx);
        let marcados = |apagados: bool| -> Vec<&(Servicio, usize)> {
            self.medida
                .servicios
                .iter()
                .filter(|(s, _)| {
                    self.marcados.contains(&s.nombre) && self.servicio_apagado(s) == apagados
                })
                .collect()
        };
        let (por_apagar, por_encender) = (marcados(false), marcados(true));
        let bytes: usize = por_apagar.iter().map(|(_, bytes)| bytes).sum();
        let (cuantos, a_encender) = (por_apagar.len(), por_encender.len());
        let vacio = filas.is_empty();
        let vista = cx.entity();

        v_flex()
            .size_full()
            .p_6()
            .gap_4()
            .child(
                v_flex().gap_1().child(div().text_2xl().font_semibold().child("Services")).child(
                    div().text_color(cx.theme().muted_foreground).child(
                        "Select the ones you don't use and turn them off with one permission \
                         prompt. If Windows turns one back on, you'll see it here.",
                    ),
                ),
            )
            .child(
                Input::new(&self.buscador)
                    .prefix(Icon::new(IconName::Search).text_color(cx.theme().muted_foreground))
                    .cleanable(true),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        TabBar::new("filtro")
                            .segmented()
                            .selected_index(self.filtro as usize)
                            .children([
                                Tab::new().label(format!("Running ({en_uso})")),
                                Tab::new().label(format!("All ({todos})")),
                                Tab::new().label(format!("Off ({apagados})")),
                            ])
                            .on_click(cx.listener(|this, indice: &usize, _, cx| {
                                this.filtro =
                                    [Filtro::EnUso, Filtro::Todos, Filtro::Apagados][*indice];
                                cx.notify();
                            })),
                    )
                    .child(div().flex_1())
                    .when(a_encender > 0, |d| {
                        d.child(
                            Button::new("encender-marcados")
                                .small()
                                .outline()
                                .icon(IconName::Undo2)
                                .label(format!("Turn on {a_encender}"))
                                .disabled(!self.libre())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.encender_marcados(window, cx);
                                })),
                        )
                    })
                    .child(
                        Button::new("apagar-marcados")
                            .small()
                            .primary()
                            .icon(IconName::Power)
                            .label(match (cuantos, bytes) {
                                (0, _) => "Turn off".to_owned(),
                                (n, 0) => format!("Turn off {n}"),
                                (n, bytes) => format!("Turn off {n} ({})", megas(bytes)),
                            })
                            .loading(self.tarea == Tarea::Cambiando)
                            .disabled(cuantos == 0 || !self.libre())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.apagar_marcados(window, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .rounded(cx.theme().radius_lg)
                    .border_1()
                    .border_color(cx.theme().border)
                    .overflow_hidden()
                    .when(vacio, |d| {
                        d.p_4().text_color(cx.theme().muted_foreground).child(
                            match self.medida.servicios.is_empty() {
                                true => "Reading services…",
                                false => "No matching services.",
                            },
                        )
                    })
                    .when(!vacio, |d| {
                        d.child(
                            uniform_list("lista-de-servicios", filas.len(), move |rango, _, cx| {
                                vista.update(cx, |this, cx| {
                                    let filas = filas[rango].iter();
                                    filas.map(|fila| this.fila_de_servicio(fila, cx)).collect()
                                })
                            })
                            .size_full(),
                        )
                    }),
            )
    }

    fn pie(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let abierta = match &self.pagina {
            Pagina::Pieza(id) => self.catalogo.pieza(id).filter(|p| self.activo(p).is_some()),
            Pagina::Limpieza | Pagina::Servicios | Pagina::Inicio => None,
        };
        let completar = match &self.pagina {
            Pagina::Pieza(id) => {
                self.catalogo.pieza(id).filter(|p| self.opciones(p) != p.completa())
            }
            Pagina::Limpieza | Pagina::Servicios | Pagina::Inicio => None,
        };
        let hay_cambios = !self.estado.activos.is_empty() || !self.estado.arranque.is_empty();
        h_flex()
            .flex_none()
            .h_12()
            .px_4()
            .gap_2()
            .border_t_1()
            .border_color(cx.theme().border)
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(Icon::new(IconName::ShieldCheck))
            .child(div().flex_1().min_w_0().truncate().child(match hay_cambios {
                true => "You can close Brickslap. Your changes stay in Windows.",
                false => "Everything you change here can be undone.",
            }))
            .when(hay_cambios, |d| {
                d.child(Button::new("ver-respaldo").small().ghost().label("Show backup").on_click(
                    cx.listener(|this, _, _, cx| {
                        cx.reveal_path(&this.gestor.archivo_restaurar());
                    }),
                ))
                .child(
                    Button::new("restaurar-todo")
                        .small()
                        .outline()
                        .icon(IconName::Undo2)
                        .label("Restore all")
                        .disabled(!self.libre())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.restaurar_todo(window, cx);
                        })),
                )
            })
            .when_some(abierta.cloned(), |d, pieza| {
                d.child(
                    Button::new("restaurar")
                        .small()
                        .outline()
                        .icon(IconName::Undo2)
                        .label("Back to Windows")
                        .disabled(!self.libre())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.restaurar(vec![pieza.id.clone()], window, cx);
                        })),
                )
            })
            .when_some(completar.cloned(), |d, pieza| {
                let falta_programa = !pieza.funciones.is_empty() && self.elegido(&pieza).is_none();
                let texto = match (self.elegido(&pieza), pieza.se_apaga()) {
                    (Some(conector), _) => format!("Replace all with {}", conector.nombre),
                    (None, true) => "Turn off".into(),
                    (None, false) => "Replace all".into(),
                };
                d.child(
                    Button::new("completar")
                        .small()
                        .primary()
                        .label(texto)
                        .disabled(falta_programa || !self.libre())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.usar(&pieza, pieza.completa(), window, cx);
                        })),
                )
            })
    }
}

impl Render for Vista {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let catalogo = self.catalogo.clone();
        let partes = match &self.pagina {
            Pagina::Servicios => Vec::new(),
            Pagina::Pieza(id) => {
                // Si borraron el archivo de la pieza abierta, se muestra la primera.
                let pieza = catalogo.pieza(id).unwrap_or(&catalogo.piezas[0]);
                self.pagina_pieza(pieza, cx)
            }
            Pagina::Limpieza => self.pagina_limpieza(cx),
            Pagina::Inicio => self.pagina_inicio(cx),
        };
        let avisos = self.sin_estado.iter().cloned().chain(
            self.catalogo.errores.iter().map(|error| format!("Couldn't use the file {error}")),
        );
        let avisos: Vec<_> = avisos
            .map(|aviso| div().text_sm().text_color(cx.theme().warning).child(aviso))
            .collect();

        let contenido = match self.pagina {
            Pagina::Servicios => self.pagina_servicios(cx).into_any_element(),
            _ => v_flex()
                .size_full()
                .overflow_y_scrollbar()
                .p_6()
                .gap_6()
                .children(avisos)
                .children(partes)
                .into_any_element(),
        };

        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(
                TitleBar::new()
                    .child(h_flex().gap_2().text_sm().child(img(LOGO).size_5()).child("Brickslap")),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .child(self.barra(cx))
                    .child(div().flex_1().min_w_0().h_full().child(contenido)),
            )
            .child(self.pie(cx))
    }
}

fn medir(catalogo: &Catalogo, estado: &Estado) -> io::Result<Medida> {
    let abiertos = procesos::listar()?;
    let todos = sistema::listar()?;
    let piezas = catalogo
        .piezas
        .iter()
        .map(|p| {
            let nombres = [p.procesos.as_slice(), &p.mide].concat();
            (p.id.clone(), memoria(&abiertos, &todos, &p.servicios, &nombres))
        })
        .collect();
    let programas = estado
        .activos
        .iter()
        .filter_map(|(id, activo)| {
            let nombres = &activo.programa.as_ref()?.procesos;
            Some((id.clone(), memoria(&abiertos, &[], &[], nombres)))
        })
        .collect();
    let usos: Vec<_> = todos
        .iter()
        .map(|s| memoria(&abiertos, &todos, std::slice::from_ref(&s.nombre), &[]))
        .collect();
    let mut servicios: Vec<_> = todos.into_iter().zip(usos).collect();
    servicios.sort_by(|(a, uso_a), (b, uso_b)| {
        uso_b.cmp(uso_a).then((b.pid != 0).cmp(&(a.pid != 0))).then(a.visible.cmp(&b.visible))
    });
    Ok(Medida { piezas, programas, servicios })
}

/// Pregunta antes de algo delicado y, si aceptan, hace `seguir`.
fn preguntar(
    titulo: impl Into<SharedString>,
    texto: impl Into<SharedString>,
    aceptar: &'static str,
    window: &mut Window,
    cx: &mut Context<Vista>,
    seguir: impl FnOnce(&mut Vista, &mut Window, &mut Context<Vista>) + 'static,
) {
    let (titulo, texto) = (titulo.into(), texto.into());
    let vista = cx.weak_entity();
    let seguir = Rc::new(RefCell::new(Some(seguir)));
    window.open_alert_dialog(cx, move |alerta, _, _| {
        let (vista, seguir) = (vista.clone(), seguir.clone());
        alerta
            .confirm()
            .title(titulo.clone())
            .description(texto.clone())
            .ok_text(aceptar)
            .ok_variant(ButtonVariant::Danger)
            .cancel_text("Cancel")
            .on_ok(move |_, window, cx| {
                if let Some(seguir) = seguir.borrow_mut().take() {
                    let _ = vista.update(cx, |this, cx| seguir(this, window, cx));
                }
                true
            })
    });
}

/// Hay ajustes que Windows lee solo al arrancar.
fn aviso_de_reinicio(cx: &App) -> impl IntoElement {
    h_flex()
        .gap_3()
        .p_3()
        .rounded(cx.theme().radius_lg)
        .border_1()
        .border_color(cx.theme().info)
        .child(Icon::new(IconName::RotateCw).text_color(cx.theme().info))
        .child(div().flex_1().min_w_0().child("Restart Windows to finish applying this change."))
}

fn icono(pieza: &Pieza) -> IconName {
    match pieza.id.as_str() {
        "explorador" => IconName::Folder,
        "busqueda" => IconName::Search,
        "escritorio" => IconName::Monitor,
        "barra" => IconName::PanelBottom,
        "taskmgr" => IconName::Activity,
        "anuncios" => IconName::Megaphone,
        "entrega" => IconName::Download,
        "explorador-opciones" => IconName::FolderOpen,
        "widgets" => IconName::LayoutDashboard,
        "telemetria" => IconName::Eye,
        "edge" => IconName::Globe,
        "ia" => IconName::Bot,
        "juegos" => IconName::Gamepad2,
        "mapas" => IconName::Map,
        _ => IconName::Settings2,
    }
}

fn avisar_error(error: io::Error, window: &mut Window, cx: &mut App) {
    let aviso = Notification::error(error.to_string()).title("Couldn't finish");
    window.push_notification(aviso, cx);
}
