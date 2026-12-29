//! Contra una rama propia del registro y servicios de mentira: no tocan nada real.

use brickslap_core::conector::Conector;
use brickslap_core::pieza::Pieza;
use brickslap_core::registro::{Registro, Valor};
use brickslap_core::sistema::{Ajuste, Antes, Control, Orden, Servicio};
use brickslap_core::{Activo, Gestor, Opciones, Pedido, Programa};
use std::collections::BTreeMap;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::{fs, io};

const SHELL: &str = r"Software\Classes\Directory\shell";
const EXPLORE: &str = r"Software\Classes\Directory\shell\explore";
const COMANDO: &str = r"Software\Classes\Directory\shell\Brickslap\command";
const EXPLORADOR: &str = r"Software\Classes\CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}";
const BARRA: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Taskband";
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const APROBADO_RUN: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const AUTOMATICO: u32 = 2;
const DESHABILITADO: u32 = 4;

/// Nombre → (inicio, corriendo).
#[derive(Default)]
struct Servicios {
    estado: Mutex<BTreeMap<String, (u32, bool)>>,
    /// Nombre del ajuste → valor.
    ajustes: Mutex<BTreeMap<String, u32>>,
    /// .exe → valor de Debugger.
    ifeo: Mutex<BTreeMap<String, String>>,
    /// Nombre de tarea → activa.
    tareas: Mutex<BTreeMap<String, bool>>,
    barra_visible: AtomicBool,
    trigger_presente: AtomicBool,
    permisos: AtomicUsize,
    abiertos: Mutex<Vec<String>>,
    despedidos: Mutex<Vec<String>>,
    sin_permiso: AtomicBool,
}

#[derive(Clone, Default)]
struct Falsos(Arc<Servicios>);

impl Control for Falsos {
    fn consultar(&self, nombre: &str) -> io::Result<Option<Antes>> {
        let estado = self.0.estado.lock().unwrap();
        Ok(estado.get(nombre).map(|&(inicio, corriendo)| Antes {
            nombre: nombre.into(),
            inicio,
            corriendo,
        }))
    }

    fn consultar_ajuste(&self, ajuste: &Ajuste) -> io::Result<Option<u32>> {
        Ok(self.0.ajustes.lock().unwrap().get(&ajuste.nombre).copied())
    }

    fn cerrar(&self, _: &[String], _: &[String]) -> io::Result<()> {
        Ok(())
    }

    fn refrescar_barra(&self) {}

    fn abrir(&self, programa: &Programa) -> io::Result<()> {
        self.0.abiertos.lock().unwrap().push(programa.nombre.clone());
        Ok(())
    }

    fn despedir(&self, programa: &Programa) -> io::Result<()> {
        let orden = format!("{} {}", programa.nombre, programa.cerrar.join(" "));
        self.0.despedidos.lock().unwrap().push(orden.trim_end().into());
        Ok(())
    }

    fn consultar_ifeo(&self, exe: &str) -> io::Result<Option<String>> {
        Ok(self.0.ifeo.lock().unwrap().get(exe).cloned())
    }

    fn consultar_tarea(&self, nombre: &str) -> io::Result<Option<bool>> {
        Ok(self.0.tareas.lock().unwrap().get(nombre).copied())
    }

    fn barra_visible(&self) -> io::Result<bool> {
        Ok(self.0.barra_visible.load(Ordering::Relaxed))
    }

    fn trigger_presente(&self) -> bool {
        self.0.trigger_presente.load(Ordering::Relaxed)
    }

    fn dependientes(&self, nombre: &str) -> io::Result<Vec<String>> {
        let todos =
            [("Base", vec!["Medio", "Punta"]), ("Medio", vec!["Punta"]), ("Red", vec!["mpssvc"])];
        let suyos = todos.into_iter().find(|(n, _)| *n == nombre).map(|(_, d)| d);
        Ok(suyos.unwrap_or_default().into_iter().map(String::from).collect())
    }

    fn ordenar(&self, ordenes: &[Orden], seguir: bool) -> io::Result<()> {
        self.0.permisos.fetch_add(1, Ordering::Relaxed);
        if self.0.sin_permiso.load(Ordering::Relaxed) {
            return Err(io::Error::other("sin permiso"));
        }
        let mut estado = self.0.estado.lock().unwrap();
        for orden in ordenes {
            let mut ajustes = self.0.ajustes.lock().unwrap();
            match orden.clone() {
                Orden::Apagar(nombre) if nombre == "Terco" => {
                    assert!(seguir, "sin seguir, esto deshace todo");
                }
                Orden::Apagar(nombre) => drop(estado.insert(nombre, (DESHABILITADO, false))),
                Orden::Restaurar(a) => drop(estado.insert(a.nombre, (a.inicio, a.corriendo))),
                Orden::Ajustar(a) => drop(ajustes.insert(a.nombre, a.valor)),
                Orden::Devolver(a) => match a.antes {
                    Some(antes) => drop(ajustes.insert(a.ajuste.nombre, antes)),
                    None => drop(ajustes.remove(&a.ajuste.nombre)),
                },
                Orden::Ifeo { exe, antes, despues } => {
                    let mut ifeo = self.0.ifeo.lock().unwrap();
                    if ifeo.get(&exe).cloned() != antes {
                        return Err(io::Error::other("otro programa cambió IFEO"));
                    }
                    ifeo.insert(exe, despues);
                }
                Orden::DevolverIfeo(a) => {
                    let mut ifeo = self.0.ifeo.lock().unwrap();
                    if ifeo.get(&a.exe).cloned() == Some(a.despues) {
                        match a.antes {
                            Some(antes) => drop(ifeo.insert(a.exe, antes)),
                            None => drop(ifeo.remove(&a.exe)),
                        }
                    }
                }
                Orden::Tarea { nombre, antes, despues } => {
                    let mut tareas = self.0.tareas.lock().unwrap();
                    if tareas.get(&nombre).copied() != Some(antes) {
                        return Err(io::Error::other("otra cosa cambió la tarea"));
                    }
                    tareas.insert(nombre, despues);
                }
                Orden::DevolverTarea(a) => {
                    let mut tareas = self.0.tareas.lock().unwrap();
                    if tareas.get(&a.nombre).copied() == Some(a.despues) {
                        tareas.insert(a.nombre, a.antes);
                    }
                }
            }
        }
        Ok(())
    }
}

struct Prueba {
    rama: String,
    carpeta: PathBuf,
    servicios: Falsos,
}

impl Prueba {
    fn nueva(nombre: &str) -> Self {
        let unico = format!("BrickslapPrueba-{}-{nombre}", std::process::id());
        let carpeta = std::env::temp_dir().join(&unico);
        fs::create_dir_all(&carpeta).unwrap();
        let servicios = Falsos::default();
        servicios.0.estado.lock().unwrap().insert("WSearch".into(), (AUTOMATICO, true));
        servicios.0.trigger_presente.store(true, Ordering::Relaxed);
        Self { rama: format!(r"Software\{unico}"), carpeta, servicios }
    }

    fn registro(&self) -> Registro {
        Registro::aislado(&self.rama)
    }

    fn gestor(&self) -> Gestor {
        let sistema = Box::new(self.servicios.clone());
        Gestor::nuevo(self.registro(), sistema, self.carpeta.clone(), self.carpeta.join("fijados"))
            .con_inicio(self.carpeta.join("inicio"))
    }

    fn pieza(&self, id: &str) -> Pieza {
        self.gestor().catalogo().pieza(id).unwrap().clone()
    }

    /// Un programa «instalado» que reemplaza a `pieza`.
    fn programa(&self, pieza: &str, nombre: &str) -> Conector {
        let programa = self.carpeta.join(format!("{nombre}.exe"));
        fs::write(&programa, "").unwrap();
        let id = self.gestor().agregar_programa(&self.pieza(pieza), &programa).unwrap();
        self.gestor().catalogo().conector(&id).unwrap().clone()
    }

    fn poner(&self, pieza: &str, con: Option<&Conector>, opciones: &Opciones) -> io::Result<()> {
        self.gestor().aplicar(&[Pedido {
            pieza: self.pieza(pieza),
            conector: con.cloned(),
            opciones: opciones.clone(),
        }])
    }

    fn sacar(&self, pieza: &str) -> io::Result<()> {
        self.gestor().restaurar(&[pieza.to_owned()])
    }

    fn ajuste(&self, nombre: &str) -> Option<u32> {
        self.servicios.0.ajustes.lock().unwrap().get(nombre).copied()
    }

    fn activo(&self, pieza: &str) -> Option<Activo> {
        self.gestor().estado().unwrap().activos.remove(pieza)
    }

    fn problema(&self, pieza: &str) -> Option<String> {
        self.gestor().problema(&self.activo(pieza).unwrap()).unwrap()
    }

    fn wsearch(&self) -> (u32, bool) {
        self.servicios.0.estado.lock().unwrap()["WSearch"]
    }

    fn sin_permiso(&self, valor: bool) {
        self.servicios.0.sin_permiso.store(valor, Ordering::Relaxed);
    }

    fn texto(&self, clave: &str, nombre: &str) -> Option<String> {
        let datos = self.registro().leer(clave, nombre).unwrap()?.datos;
        let letras: Vec<u16> = datos.as_chunks().0.iter().map(|b| u16::from_le_bytes(*b)).collect();
        Some(String::from_utf16(&letras).unwrap().trim_end_matches('\0').to_owned())
    }

    fn permisos(&self) -> usize {
        self.servicios.0.permisos.load(Ordering::Relaxed)
    }

    fn limpio(&self) -> bool {
        !self.registro().existe("Software").unwrap()
            && !self.carpeta.join("state.json").exists()
            && !self.gestor().archivo_restaurar().exists()
    }
}

impl Drop for Prueba {
    fn drop(&mut self) {
        let _ =
            Command::new("reg").args(["delete", &format!(r"HKCU\{}", self.rama), "/f"]).output();
        let _ = fs::remove_dir_all(&self.carpeta);
    }
}

fn opciones(funciones: &[&str], apagada: bool) -> Opciones {
    Opciones { funciones: funciones.iter().map(|&f| f.into()).collect(), apagada }
}

#[test]
fn activar_y_restaurar_no_deja_rastros() {
    let prueba = Prueba::nueva("rastros");
    let nuevo = prueba.programa("explorador", "Mi Explorador");
    prueba
        .poner("explorador", Some(&nuevo), &opciones(&["icono", "carpetas", "win-e"], false))
        .unwrap();

    let ruta = prueba.carpeta.join("Mi Explorador.exe");
    assert_eq!(prueba.texto(SHELL, "").as_deref(), Some("Brickslap"));
    assert_eq!(prueba.texto(COMANDO, ""), Some(format!("\"{}\" \"%V\"", ruta.display())));
    for verbo in ["open", "opennewwindow"] {
        let clave = format!(r"{EXPLORADOR}\shell\{verbo}\command");
        assert_eq!(prueba.texto(&clave, ""), Some(format!("\"{}\"", ruta.display())));
        assert_eq!(prueba.texto(&clave, "DelegateExecute").as_deref(), Some(""));
    }
    assert_eq!(prueba.ajuste("EnabledState"), Some(1));
    assert!(!prueba.registro().existe(RUN).unwrap(), "nada nuestro arranca con Windows");

    prueba.sacar("explorador").unwrap();
    assert!(prueba.limpio());
}

#[test]
fn el_icono_fijado_cambia_y_vuelve_igual() {
    let prueba = Prueba::nueva("icono");
    let registro = prueba.registro();
    let fijados = prueba.carpeta.join("fijados");
    fs::create_dir_all(&fijados).unwrap();
    let utf16 = |t: &str| t.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<_>>();
    let binario = |datos: Vec<u8>| Valor { tipo: 3, datos };
    // Una sola entrada: [0][largo][ubicación][0xFF], y su acceso directo.
    let ubicacion = utf16("File Explorer.lnk\0");
    let largo = (ubicacion.len() as u32).to_le_bytes();
    let lista = binario([&[0][..], &largo, &ubicacion, &[0xFF]].concat());
    let resueltos = binario(vec![2, 0, 0, 0, 7, 7]);
    registro.escribir(BARRA, "Favorites", &lista).unwrap();
    registro.escribir(BARRA, "FavoritesResolve", &resueltos).unwrap();

    let icono = opciones(&["icono"], false);
    let accesos =
        || fs::read_dir(&fijados).unwrap().map(|e| e.unwrap().file_name()).collect::<Vec<_>>();
    for nombre in ["uno", "dos"] {
        let programa = prueba.programa("explorador", nombre);
        prueba.poner("explorador", Some(&programa), &icono).unwrap();
        assert_eq!(accesos(), [format!("{nombre}.lnk").as_str()]);
        let ahora = registro.leer(BARRA, "Favorites").unwrap().unwrap().datos;
        let nombra = |t: &str| ahora.windows(t.len() * 2).any(|parte| parte == utf16(t));
        assert!(
            nombra(&format!("{nombre}.lnk")) && nombra(&format!("Brickslap.explorador-{nombre}"))
        );
        assert!(!nombra("File Explorer.lnk"));
    }
    prueba.sacar("explorador").unwrap();
    assert!(accesos().is_empty());
    assert_eq!(registro.leer(BARRA, "Favorites").unwrap(), Some(lista));
    assert_eq!(registro.leer(BARRA, "FavoritesResolve").unwrap(), Some(resueltos));
}

#[test]
fn el_escritorio_vuelve_solo_si_falta_la_app() {
    let prueba = Prueba::nueva("escritorio");
    let nuevo = prueba.programa("escritorio", "Mi Escritorio");
    prueba.poner("escritorio", Some(&nuevo), &opciones(&["escritorio"], false)).unwrap();
    let sesion = r"Software\Microsoft\Windows NT\CurrentVersion\Winlogon";
    let orden = prueba.texto(sesion, "Shell").unwrap();
    assert!(!orden.contains(','), "Windows lo partiría en dos: {orden}");

    // La orden de verdad, con la rama de la prueba y sin abrir nada.
    let ruta = prueba.carpeta.join("Mi Escritorio.exe");
    let correr = || {
        let orden = orden
            .replace(r"HKCU\", &format!(r"HKCU\{}\", prueba.rama))
            .replace("start \"\"", "echo");
        let (programa, resto) = orden.split_once(' ').unwrap();
        let salida = Command::new(programa).raw_arg(resto).output().unwrap();
        String::from_utf8_lossy(&salida.stdout).into_owned()
    };
    assert!(correr().contains("Mi Escritorio.exe"));
    assert!(prueba.texto(sesion, "Shell").is_some());
    fs::remove_file(ruta).unwrap();
    assert!(correr().contains("explorer.exe"));
    assert_eq!(prueba.texto(sesion, "Shell"), None);

    prueba.sacar("escritorio").unwrap();
    assert!(prueba.limpio());
}

#[test]
fn vuelve_lo_que_habia_antes_aunque_se_cambie_de_programa() {
    let prueba = Prueba::nueva("previo");
    let registro = prueba.registro();
    // REG_EXPAND_SZ: también tiene que volver el tipo.
    let previo = Valor { tipo: 2, ..Valor::texto("otro-programa") };
    registro.escribir(SHELL, "", &previo).unwrap();
    registro.escribir(EXPLORE, "ajeno", &Valor::texto("intacto")).unwrap();

    let carpetas = opciones(&["carpetas"], false);
    prueba.poner("explorador", Some(&prueba.programa("explorador", "uno")), &carpetas).unwrap();
    prueba.poner("explorador", Some(&prueba.programa("explorador", "dos")), &carpetas).unwrap();
    assert!(prueba.texto(COMANDO, "").unwrap().contains("dos.exe"));
    assert!(!registro.existe(&format!(r"{EXPLORE}\command")).unwrap());

    prueba.sacar("explorador").unwrap();
    assert_eq!(registro.leer(SHELL, "").unwrap(), Some(previo));
    assert_eq!(prueba.texto(EXPLORE, "ajeno").as_deref(), Some("intacto"));
    assert!(!registro.existe(RUN).unwrap());
}

#[test]
fn al_cambiar_de_programa_explorar_tambien_cambia() {
    let prueba = Prueba::nueva("explorar");
    let carpetas = opciones(&["carpetas"], false);
    for nombre in ["uno", "dos"] {
        let programa = prueba.programa("explorador", nombre);
        prueba.poner("explorador", Some(&programa), &carpetas).unwrap();
        let comando = prueba.texto(&format!(r"{EXPLORE}\command"), "").unwrap();
        assert!(comando.contains(&format!("{nombre}.exe")), "{comando}");
    }
}

#[test]
fn respeta_lo_que_otro_programa_cambio_despues() {
    let prueba = Prueba::nueva("ajeno");
    let nuevo = prueba.programa("explorador", "uno");
    prueba.poner("explorador", Some(&nuevo), &opciones(&["carpetas"], false)).unwrap();
    assert_eq!(prueba.problema("explorador"), None);

    prueba.registro().escribir(SHELL, "", &Valor::texto("tercero")).unwrap();
    assert!(prueba.problema("explorador").unwrap().contains("Another program"));

    prueba.sacar("explorador").unwrap();
    assert_eq!(prueba.texto(SHELL, "").as_deref(), Some("tercero"));
    assert_eq!(prueba.texto(COMANDO, ""), None);
}

#[test]
fn se_recupera_de_un_corte_a_la_mitad() {
    let prueba = Prueba::nueva("corte");
    let nuevo = prueba.programa("explorador", "uno");
    prueba.poner("explorador", Some(&nuevo), &opciones(&["carpetas"], false)).unwrap();
    // Como si solo hubiera llegado a escribir una parte.
    let mut parcial = prueba.activo("explorador").unwrap().respaldo;
    parcial.cambios.retain(|c| c.clave == COMANDO);
    parcial.revertir(&prueba.registro()).unwrap();

    prueba.sacar("explorador").unwrap();
    assert!(prueba.limpio());
}

#[test]
fn sin_programa_no_toca_nada_y_avisa() {
    let prueba = Prueba::nueva("falta");
    let nuevo = prueba.programa("explorador", "uno");
    let ruta = prueba.carpeta.join("uno.exe");
    let carpetas = opciones(&["carpetas"], false);

    assert!(prueba.poner("explorador", None, &carpetas).is_err());
    fs::remove_file(&ruta).unwrap();
    assert!(prueba.poner("explorador", Some(&nuevo), &carpetas).is_err());
    assert!(prueba.limpio());

    fs::write(&ruta, "").unwrap();
    prueba.poner("explorador", Some(&nuevo), &carpetas).unwrap();
    fs::remove_file(&ruta).unwrap();
    assert!(prueba.problema("explorador").unwrap().contains("no longer installed"));
}

#[test]
fn apaga_un_servicio_y_lo_devuelve_como_estaba() {
    let prueba = Prueba::nueva("servicio");
    prueba.poner("busqueda", None, &opciones(&[], true)).unwrap();
    assert_eq!(prueba.wsearch(), (DESHABILITADO, false));

    // Volver a aplicar no confunde «apagado» con el estado original.
    prueba.poner("busqueda", None, &opciones(&[], true)).unwrap();
    assert_eq!(prueba.permisos(), 1);

    prueba.sacar("busqueda").unwrap();
    assert_eq!(prueba.wsearch(), (AUTOMATICO, true));
    assert!(prueba.limpio());
}

#[test]
fn negar_el_permiso_no_cambia_nada() {
    let prueba = Prueba::nueva("permiso");
    let nuevo = prueba.programa("explorador", "uno");
    let carpetas = opciones(&["carpetas"], false);
    prueba.poner("explorador", Some(&nuevo), &carpetas).unwrap();
    prueba.sin_permiso(true);
    let todo = prueba.pieza("explorador").completa();
    assert!(prueba.poner("explorador", Some(&nuevo), &todo).is_err());
    assert_eq!(prueba.activo("explorador").unwrap().opciones(), carpetas);
    assert_eq!(prueba.problema("explorador"), None);
    prueba.sacar("explorador").unwrap();
    assert!(prueba.poner("busqueda", None, &opciones(&[], true)).is_err());
    assert!(prueba.limpio());

    prueba.sin_permiso(false);
    prueba.poner("busqueda", None, &opciones(&[], true)).unwrap();
    prueba.sin_permiso(true);
    assert!(prueba.sacar("busqueda").is_err());
    assert!(prueba.activo("busqueda").unwrap().apagada, "sigue apagado y se puede reintentar");

    prueba.sin_permiso(false);
    prueba.sacar("busqueda").unwrap();
    assert_eq!(prueba.wsearch(), (AUTOMATICO, true));
    assert!(prueba.limpio());
}

#[test]
fn avisa_y_repara_si_windows_enciende_el_servicio() {
    let prueba = Prueba::nueva("revive");
    prueba.poner("busqueda", None, &opciones(&[], true)).unwrap();
    prueba.servicios.0.estado.lock().unwrap().insert("WSearch".into(), (3, true));
    assert!(prueba.problema("busqueda").unwrap().contains("turned WSearch back on"));

    prueba.poner("busqueda", None, &opciones(&[], true)).unwrap();
    assert_eq!(prueba.problema("busqueda"), None);
    prueba.sacar("busqueda").unwrap();
    assert_eq!(prueba.wsearch(), (AUTOMATICO, true));
}

#[test]
fn las_piezas_no_se_pisan_y_comparten_un_permiso() {
    let prueba = Prueba::nueva("varias");
    prueba.servicios.0.ajustes.lock().unwrap().insert("AllowTelemetry".into(), 3);
    prueba.servicios.0.estado.lock().unwrap().insert("DiagTrack".into(), (AUTOMATICO, true));
    let explorador = prueba.programa("explorador", "uno");
    prueba.poner("explorador", Some(&explorador), &opciones(&["carpetas"], false)).unwrap();
    assert_eq!(prueba.permisos(), 0, "carpetas no pide administrador");

    let pedidos: Vec<_> = ["widgets", "telemetria", "busqueda"]
        .map(|id| prueba.pieza(id))
        .into_iter()
        .map(|pieza| Pedido { opciones: pieza.completa(), pieza, conector: None })
        .collect();
    prueba.gestor().aplicar(&pedidos).unwrap();
    assert_eq!(prueba.permisos(), 1);
    assert_eq!(prueba.ajuste("DisableWidgetsBoard"), Some(0));
    assert_eq!(prueba.ajuste("AllowTelemetry"), Some(0));
    assert_eq!(prueba.wsearch(), (DESHABILITADO, false));

    prueba.sacar("explorador").unwrap();
    assert_eq!(prueba.wsearch(), (DESHABILITADO, false));
    let resto = ["widgets", "telemetria", "busqueda"].map(String::from);
    prueba.gestor().restaurar(&resto).unwrap();
    assert_eq!(prueba.permisos(), 2);
    assert_eq!(prueba.ajuste("DisableWidgetsBoard"), None);
    assert_eq!(prueba.ajuste("AllowTelemetry"), Some(3));
    assert_eq!(prueba.wsearch(), (AUTOMATICO, true));
    assert!(prueba.limpio());
}

#[test]
fn otra_barra_se_abre_y_al_volver_se_cierra() {
    let prueba = Prueba::nueva("barra");
    // El mismo programa que el conector incluido, elegido a mano: hereda cómo se cierra.
    let smooth = prueba.programa("barra", "Smooth");
    let otra = prueba.programa("barra", "otra");
    let barra = opciones(&["barra"], false);
    let abiertos = || prueba.servicios.0.abiertos.lock().unwrap().clone();
    let despedidos = || prueba.servicios.0.despedidos.lock().unwrap().clone();

    prueba.poner("barra", Some(&smooth), &barra).unwrap();
    assert_eq!(prueba.permisos(), 0);
    assert_eq!(abiertos(), ["Smooth"]);
    assert!(prueba.texto(RUN, "Brickslap barra").unwrap().contains("Smooth.exe"));
    // Repararla no la cierra.
    prueba.poner("barra", Some(&smooth), &barra).unwrap();
    assert!(despedidos().is_empty());

    prueba.poner("barra", Some(&otra), &barra).unwrap();
    assert_eq!(despedidos(), ["Smooth --quit"]);
    assert_eq!(abiertos().last().unwrap(), "otra");

    prueba.sacar("barra").unwrap();
    assert_eq!(despedidos(), ["Smooth --quit", "otra"]);
    assert!(prueba.limpio());
}

#[test]
fn un_reemplazo_residente_lo_inicia_windows() {
    let prueba = Prueba::nueva("residente");
    let conector = prueba.programa("busqueda", "buscador");
    prueba.poner("busqueda", Some(&conector), &opciones(&[], true)).unwrap();
    let esperado = format!("\"{}\"", prueba.carpeta.join("buscador.exe").display());
    assert_eq!(*prueba.servicios.0.abiertos.lock().unwrap(), ["buscador"]);
    assert_eq!(prueba.texto(RUN, "Brickslap busqueda"), Some(esperado));
    prueba.sacar("busqueda").unwrap();
    assert!(prueba.limpio());
}

#[test]
fn reemplaza_task_manager_por_ifeo_y_vuelve() {
    let prueba = Prueba::nueva("taskmgr");
    let argus = prueba.programa("taskmgr", "Argus");
    let reemplazar = opciones(&["reemplazar"], false);
    prueba.poner("taskmgr", Some(&argus), &reemplazar).unwrap();
    assert_eq!(prueba.permisos(), 1);
    let trigger = std::env::var("ProgramFiles").unwrap() + r"\Brickslap\trigger.exe";
    let esperado = format!(
        "\"{}\" {} \"{}\"",
        trigger,
        brickslap_core::trigger::ARGUMENTO,
        prueba.carpeta.join("Argus.exe").display()
    );
    assert_eq!(prueba.servicios.0.ifeo.lock().unwrap().get("taskmgr.exe"), Some(&esperado));
    assert_eq!(prueba.problema("taskmgr"), None);
    // El comando que Windows ejecuta de verdad: IFEO inserta el Debugger delante de la línea
    // original, así que el lanzador recibe el reemplazo y la ruta del taskmgr.exe original.
    let linea = format!("{esperado} \"C:\\Windows\\System32\\taskmgr.exe\"");
    assert!(linea.contains(" --trigger "));
    let argumentos: Vec<String> = linea
        .split('"')
        .filter(|parte| !parte.trim().is_empty())
        .map(|parte| parte.trim().to_owned())
        .collect();
    assert_eq!(argumentos.len(), 4, "{argumentos:?}");
    assert_eq!(argumentos[1], brickslap_core::trigger::ARGUMENTO);
    assert_eq!(argumentos[2], prueba.carpeta.join("Argus.exe").display().to_string());
    assert_eq!(argumentos[3], r"C:\Windows\System32\taskmgr.exe");

    // Cambiar de reemplazo actualiza el Debugger sin perder el original.
    let otro = prueba.programa("taskmgr", "Otro");
    prueba.poner("taskmgr", Some(&otro), &reemplazar).unwrap();
    assert!(prueba.servicios.0.ifeo.lock().unwrap()["taskmgr.exe"].contains("Otro.exe"));
    assert_eq!(prueba.activo("taskmgr").unwrap().ifeo.unwrap().antes, None);

    prueba.sacar("taskmgr").unwrap();
    assert!(prueba.servicios.0.ifeo.lock().unwrap().is_empty());
    assert!(prueba.limpio());
}

#[test]
fn no_pisa_el_debugger_de_otro_programa() {
    let prueba = Prueba::nueva("tarea-ajena");
    let argus = prueba.programa("taskmgr", "Argus");
    prueba.servicios.0.ifeo.lock().unwrap().insert("taskmgr.exe".into(), "otro-proceso".into());
    assert!(prueba.poner("taskmgr", Some(&argus), &opciones(&["reemplazar"], false)).is_err());
    assert_eq!(prueba.servicios.0.ifeo.lock().unwrap()["taskmgr.exe"], "otro-proceso");
    assert!(!prueba.carpeta.join("state.json").exists());

    prueba.servicios.0.ifeo.lock().unwrap().clear();
    prueba.poner("taskmgr", Some(&argus), &opciones(&["reemplazar"], false)).unwrap();
    prueba.servicios.0.ifeo.lock().unwrap().insert("taskmgr.exe".into(), "tercero".into());
    assert!(prueba.problema("taskmgr").unwrap().contains("Another program"));
    prueba.sacar("taskmgr").unwrap();
    assert_eq!(prueba.servicios.0.ifeo.lock().unwrap()["taskmgr.exe"], "tercero");
}

#[test]
fn cualquier_exe_de_windows_se_puede_reemplazar() {
    let prueba = Prueba::nueva("cualquier-exe");
    let original = prueba.carpeta.join("regedit.exe");
    fs::write(&original, "").unwrap();
    let id = prueba.gestor().agregar_aplicacion(&original).unwrap();
    assert_eq!(id, "programa-regedit");
    assert_eq!(prueba.gestor().agregar_aplicacion(&original).unwrap(), id);
    let pieza = prueba.pieza(&id);
    assert_eq!(pieza.ejecutable.as_deref(), Some("regedit.exe"));
    assert_eq!(pieza.funciones[0].accion, brickslap_core::pieza::Accion::Ejecutable);

    let reemplazo = prueba.programa(&id, "MiEditor");
    prueba.poner(&id, Some(&reemplazo), &opciones(&["reemplazar"], false)).unwrap();
    assert!(prueba.servicios.0.ifeo.lock().unwrap()["regedit.exe"].contains("MiEditor.exe"));
    prueba.sacar(&id).unwrap();
    assert!(prueba.servicios.0.ifeo.lock().unwrap().is_empty());

    let explorer = prueba.carpeta.join("explorer.exe");
    fs::write(&explorer, "").unwrap();
    assert!(prueba.gestor().agregar_aplicacion(&explorer).is_err());
    assert!(prueba.gestor().agregar_aplicacion(&prueba.carpeta.join("nada.exe")).is_err());
}

#[test]
fn el_reg_restaura_el_debugger_de_tarea() {
    let prueba = Prueba::nueva("reg-ifeo");
    let argus = prueba.programa("taskmgr", "Argus");
    prueba.poner("taskmgr", Some(&argus), &opciones(&["reemplazar"], false)).unwrap();
    let datos = fs::read(prueba.gestor().archivo_restaurar()).unwrap();
    let letras: Vec<u16> = datos.as_chunks().0.iter().map(|b| u16::from_le_bytes(*b)).collect();
    let rama = format!(r"HKEY_CURRENT_USER\{}\", prueba.rama);
    let texto = String::from_utf16(&letras)
        .unwrap()
        .replace(r"HKEY_CURRENT_USER\", &rama)
        .replace(r"HKEY_LOCAL_MACHINE\", &rama);
    assert!(texto.contains(r"Image File Execution Options\taskmgr.exe"));
    let copia = prueba.carpeta.join("copia-ifeo.reg");
    fs::write(&copia, texto.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<_>>()).unwrap();
    let importar = Command::new("reg").arg("import").arg(&copia).output().unwrap();
    assert!(importar.status.success());
    let clave =
        r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\taskmgr.exe";
    assert_eq!(prueba.registro().leer(clave, "Debugger").unwrap(), None);
}

#[test]
fn cualquier_servicio_puede_ser_una_pieza() {
    let prueba = Prueba::nueva("cualquiera");
    let servicio =
        |nombre: &str| Servicio { nombre: nombre.into(), visible: nombre.into(), pid: 0 };
    prueba.servicios.0.estado.lock().unwrap().insert("Cola Rara".into(), (AUTOMATICO, false));

    let id = prueba.gestor().agregar_servicio(&servicio("Cola Rara")).unwrap();
    assert_eq!(prueba.gestor().agregar_servicio(&servicio("cola rara")).unwrap(), id);
    assert!(prueba.programa(&id, "cola nueva").residente);
    prueba.poner(&id, None, &opciones(&[], true)).unwrap();
    assert_eq!(prueba.servicios.consultar("Cola Rara").unwrap().unwrap().inicio, DESHABILITADO);
    prueba.sacar(&id).unwrap();
    assert_eq!(prueba.servicios.consultar("Cola Rara").unwrap().unwrap().inicio, AUTOMATICO);

    assert_eq!(prueba.gestor().agregar_servicio(&servicio("wsearch")).unwrap(), "busqueda");
    assert_eq!(
        prueba.gestor().agregar_servicio(&servicio("WinDefend")).unwrap(),
        "servicio-windefend"
    );
}

#[test]
fn apaga_muchos_servicios_con_un_permiso_y_dice_cual_no_se_dejo() {
    let prueba = Prueba::nueva("muchos");
    for nombre in ["Base", "Medio", "Punta", "Terco"] {
        prueba.servicios.0.estado.lock().unwrap().insert(nombre.into(), (AUTOMATICO, true));
    }
    let gestor = prueba.gestor();
    let nombres = |lista: &[&str]| lista.iter().map(|&n| n.to_owned()).collect::<Vec<_>>();
    assert_eq!(
        gestor.planear_apagado(&nombres(&["Medio", "Base", "Terco"])).unwrap(),
        ["Punta", "Medio", "Base", "Terco"]
    );
    assert_eq!(gestor.planear_apagado(&nombres(&["Red"])).unwrap(), ["mpssvc", "Red"]);

    let servicio =
        |nombre: &str| Servicio { nombre: nombre.into(), visible: nombre.into(), pid: 0 };
    let todos = ["Punta", "Medio", "Base", "Terco", "WSearch"].map(servicio);
    assert_eq!(gestor.apagar_servicios(&todos).unwrap(), ["Terco"]);
    assert_eq!(prueba.permisos(), 1);
    assert_eq!(prueba.wsearch(), (DESHABILITADO, false));
    let puestas: Vec<_> = gestor.estado().unwrap().activos.into_keys().collect();
    assert_eq!(puestas, ["busqueda", "servicio-base", "servicio-medio", "servicio-punta"]);

    gestor.restaurar(&puestas).unwrap();
    assert_eq!(prueba.permisos(), 2);
    let estado = prueba.servicios.0.estado.lock().unwrap().clone();
    assert!(estado.values().all(|s| *s == (AUTOMATICO, true)), "{estado:?}");
    assert!(prueba.limpio());
}

#[test]
fn el_archivo_reg_restaura_sin_el_programa() {
    let prueba = Prueba::nueva("reg");
    let registro = prueba.registro();
    let previo = Valor { tipo: 2, ..Valor::texto(r#"con "comillas" y ñ"#) };
    registro.escribir(SHELL, "", &previo).unwrap();
    let nuevo = prueba.programa("explorador", "uno");
    prueba.poner("explorador", Some(&nuevo), &opciones(&["carpetas"], false)).unwrap();
    prueba.poner("busqueda", None, &opciones(&[], true)).unwrap();
    prueba.poner("widgets", None, &opciones(&[], true)).unwrap();

    // El archivo apunta al registro real; acá se lo lleva a la rama de la prueba.
    let datos = fs::read(prueba.gestor().archivo_restaurar()).unwrap();
    let letras: Vec<u16> = datos.as_chunks().0.iter().map(|b| u16::from_le_bytes(*b)).collect();
    let rama = format!(r"HKEY_CURRENT_USER\{}\", prueba.rama);
    let texto = String::from_utf16(&letras)
        .unwrap()
        .replace(r"HKEY_CURRENT_USER\", &rama)
        .replace(r"HKEY_LOCAL_MACHINE\", &rama);
    let copia = prueba.carpeta.join("copia.reg");
    fs::write(&copia, texto.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<_>>()).unwrap();
    let importar = Command::new("reg").arg("import").arg(&copia).output().unwrap();
    assert!(importar.status.success());

    assert_eq!(registro.leer(SHELL, "").unwrap(), Some(previo));
    for clave in [r"Software\Classes\Directory\shell\Brickslap", EXPLORE] {
        assert!(!registro.existe(clave).unwrap(), "{clave}");
    }
    let inicio = registro.leer(r"SYSTEM\CurrentControlSet\Services\WSearch", "Start").unwrap();
    assert_eq!(inicio.unwrap().datos, AUTOMATICO.to_le_bytes());
    let widgets = r"SOFTWARE\Policies\Microsoft\Dsh";
    assert_eq!(registro.leer(widgets, "DisableWidgetsBoard").unwrap(), None);
}

#[test]
fn un_archivo_roto_no_tapa_a_los_demas() {
    let prueba = Prueba::nueva("rotos");
    prueba.programa("explorador", "bueno");
    let escribir = |ruta: &str, texto: &str| {
        let ruta = prueba.carpeta.join(ruta);
        fs::create_dir_all(ruta.parent().unwrap()).unwrap();
        fs::write(ruta, texto).unwrap();
    };
    escribir("connectors/a.toml", "esto no es toml");
    escribir("connectors/b.toml", "id='b'\npieza='explorador'\nnombre='B'\nprograma=['C:\\b.exe']");
    escribir("connectors/c.toml", "id='c'\npieza='no-existe'\nnombre='C'\nprograma=[]");
    escribir("parts/d.toml", "id='d'\nnombre='D'\noriginal='D'\nservicios=['rpcss']");
    escribir("parts/e.toml", "id='e'\nnombre='E'\noriginal='E'\nprocesos=['Explorer.exe']");
    escribir("parts/f.toml", "id='f'\nnombre='F'\noriginal='F'");

    let catalogo = prueba.gestor().catalogo();
    let piezas: Vec<_> = catalogo.piezas.iter().map(|p| p.id.as_str()).collect();
    let conectores: Vec<_> = catalogo.conectores.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(piezas.last(), Some(&"d"), "{piezas:?}");
    assert_eq!(
        conectores,
        [
            "files",
            "everything",
            "smooth",
            "argus",
            "procexp",
            "cairo",
            "explorerpp",
            "explorador-bueno"
        ]
    );
    assert_eq!(catalogo.errores.len(), 5, "{:?}", catalogo.errores);
}

#[test]
fn rechaza_lo_que_no_es_un_reemplazo() {
    let prueba = Prueba::nueva("rechaza");
    let texto = prueba.carpeta.join("notas.txt");
    let original = prueba.carpeta.join("widgets.exe");
    fs::write(&texto, "").unwrap();
    fs::write(&original, "").unwrap();
    let gestor = prueba.gestor();
    assert!(gestor.agregar_programa(&prueba.pieza("explorador"), &texto).is_err());
    let explorer = r"C:\Windows\explorer.exe".as_ref();
    assert!(gestor.agregar_programa(&prueba.pieza("explorador"), explorer).is_err());
    assert!(gestor.agregar_programa(&prueba.pieza("widgets"), &original).is_err());
    assert!(!prueba.carpeta.join("connectors").exists());
}

#[test]
fn avisa_si_la_barra_de_windows_sigue_visible() {
    let prueba = Prueba::nueva("barra-visible");
    let smooth = prueba.programa("barra", "Smooth");
    let barra = opciones(&["barra"], false);
    prueba.poner("barra", Some(&smooth), &barra).unwrap();
    assert_eq!(prueba.problema("barra"), None);

    prueba.servicios.0.barra_visible.store(true, Ordering::Relaxed);
    let aviso = prueba.problema("barra").unwrap();
    assert!(aviso.contains("taskbar is still showing"), "{aviso}");
    assert!(aviso.contains("Smooth"), "{aviso}");

    prueba.servicios.0.barra_visible.store(false, Ordering::Relaxed);
    assert_eq!(prueba.problema("barra"), None);
    prueba.sacar("barra").unwrap();
    assert!(prueba.limpio());
}

#[test]
fn avisa_si_falta_el_lanzador_y_reparar_lo_repone() {
    let prueba = Prueba::nueva("trigger");
    let argus = prueba.programa("taskmgr", "Argus");
    let reemplazar = opciones(&["reemplazar"], false);
    prueba.servicios.0.trigger_presente.store(false, Ordering::Relaxed);
    prueba.poner("taskmgr", Some(&argus), &reemplazar).unwrap();
    assert!(prueba.problema("taskmgr").unwrap().contains("trigger file is missing"));

    let permisos = prueba.permisos();
    prueba.poner("taskmgr", Some(&argus), &reemplazar).unwrap();
    assert_eq!(prueba.permisos(), permisos + 1, "reparar pide permiso para copiar el lanzador");
    assert!(prueba.servicios.0.ifeo.lock().unwrap()["taskmgr.exe"].contains("Argus.exe"));

    prueba.servicios.0.trigger_presente.store(true, Ordering::Relaxed);
    assert_eq!(prueba.problema("taskmgr"), None);
    prueba.sacar("taskmgr").unwrap();
    assert!(prueba.limpio());
}

#[test]
fn apaga_las_tareas_de_telemetria_y_las_vuelve_a_encender() {
    let prueba = Prueba::nueva("tareas");
    let telemetria = prueba.pieza("telemetria");
    assert!(telemetria.tareas.len() >= 4);
    prueba.servicios.0.estado.lock().unwrap().insert("DiagTrack".into(), (AUTOMATICO, true));
    let existentes = &telemetria.tareas[..2];
    for tarea in existentes {
        prueba.servicios.0.tareas.lock().unwrap().insert(tarea.clone(), true);
    }

    prueba.poner("telemetria", None, &opciones(&[], true)).unwrap();
    assert_eq!(prueba.permisos(), 1);
    for tarea in existentes {
        assert!(!prueba.servicios.0.tareas.lock().unwrap()[tarea]);
    }
    assert_eq!(prueba.problema("telemetria"), None);

    let una = existentes[0].clone();
    prueba.servicios.0.tareas.lock().unwrap().insert(una.clone(), true);
    assert!(prueba.problema("telemetria").unwrap().contains("task back on"));
    prueba.poner("telemetria", None, &opciones(&[], true)).unwrap();
    assert!(!prueba.servicios.0.tareas.lock().unwrap()[&una]);

    prueba.sacar("telemetria").unwrap();
    for tarea in existentes {
        assert!(prueba.servicios.0.tareas.lock().unwrap()[tarea]);
    }
    assert_eq!(prueba.wsearch(), (AUTOMATICO, true));
    assert!(prueba.limpio());
}

#[test]
fn la_vista_previa_muestra_lo_que_se_toca_sin_tocarlo() {
    let prueba = Prueba::nueva("previa");
    let gestor = prueba.gestor();
    prueba.servicios.0.tareas.lock().unwrap().insert(r"\Tareas\Una".into(), true);
    prueba.servicios.0.estado.lock().unwrap().insert("WSearch".into(), (AUTOMATICO, true));

    let anuncios =
        Pedido { pieza: prueba.pieza("anuncios"), conector: None, opciones: opciones(&[], true) };
    let previa = gestor.vista_previa(&[anuncios]).unwrap();
    assert!(previa.pide_permiso);
    assert!(
        previa.cambios.iter().any(|c| c.contains(
            r"HKCU\Software\Policies\Microsoft\Windows\Explorer\DisableSearchBoxSuggestions = 1"
        )),
        "{:?}",
        previa.cambios
    );
    assert!(
        previa.cambios.iter().any(|c| c.contains(
            r"Policy    HKLM\SOFTWARE\Policies\Microsoft\Windows\CloudContent\DisableWindowsConsumerFeatures = 1"
        )),
        "{:?}",
        previa.cambios
    );
    assert_eq!(prueba.permisos(), 0);
    assert_eq!(
        prueba
            .registro()
            .leer(r"Software\Policies\Microsoft\Windows\Explorer", "DisableSearchBoxSuggestions")
            .unwrap(),
        None
    );

    let busqueda =
        Pedido { pieza: prueba.pieza("busqueda"), conector: None, opciones: opciones(&[], true) };
    let previa = gestor.vista_previa(&[busqueda]).unwrap();
    assert!(previa.pide_permiso);
    assert!(previa.cambios.iter().any(|c| c.contains("Service   WSearch stops")));
    assert_eq!(prueba.permisos(), 0);

    // Solo preferencias del usuario: no pide administrador.
    let preferencias = Pedido {
        pieza: prueba.pieza("explorador-opciones"),
        conector: None,
        opciones: opciones(&[], true),
    };
    let previa = gestor.vista_previa(&[preferencias]).unwrap();
    assert!(!previa.pide_permiso, "{:?}", previa.cambios);
    assert_eq!(prueba.permisos(), 0);

    prueba.poner("busqueda", None, &opciones(&[], true)).unwrap();
    assert_eq!(prueba.permisos(), 1);
    let previa = gestor.vista_previa_restaurar(&["busqueda".to_owned()]).unwrap();
    assert!(previa.pide_permiso);
    assert!(previa.cambios.iter().any(|c| c.contains("Service   WSearch starts again")));
}

#[test]
fn las_preferencias_de_explorer_no_piden_administrador() {
    let prueba = Prueba::nueva("preferencias");
    let pieza = prueba.pieza("explorador-opciones");
    assert!(!pieza.pide_permiso());
    prueba.poner("explorador-opciones", None, &opciones(&[], true)).unwrap();
    assert_eq!(prueba.permisos(), 0);
    let avanzado = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";
    let valor = prueba.registro().leer(avanzado, "HideFileExt").unwrap().unwrap();
    assert_eq!(valor.datos, 0u32.to_le_bytes());

    let datos = fs::read(prueba.gestor().archivo_restaurar()).unwrap();
    let letras: Vec<u16> = datos.as_chunks().0.iter().map(|b| u16::from_le_bytes(*b)).collect();
    let texto = String::from_utf16(&letras).unwrap();
    assert!(texto.contains(
        r"[HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced]"
    ));
    assert!(texto.contains(r#""HideFileExt"=-"#));

    prueba.sacar("explorador-opciones").unwrap();
    assert_eq!(prueba.registro().leer(avanzado, "HideFileExt").unwrap(), None);
    assert!(prueba.limpio());
}

#[test]
fn apaga_y_enciende_apps_de_inicio() {
    let prueba = Prueba::nueva("arranque");
    let registro = prueba.registro();
    registro.escribir(RUN, "App", &Valor::texto(r#""C:\App\app.exe" --min"#)).unwrap();
    registro.escribir(RUN, "Brickslap barra", &Valor::texto(r#""C:\Smooth\smooth.exe""#)).unwrap();
    let inicio = prueba.carpeta.join("inicio");
    fs::create_dir_all(&inicio).unwrap();
    fs::write(inicio.join("Notas.lnk"), "").unwrap();
    fs::write(inicio.join("leer.txt"), "").unwrap();

    let gestor = prueba.gestor();
    let apps = gestor.arranque().unwrap();
    let nombres: Vec<_> = apps.iter().map(|a| a.nombre.as_str()).collect();
    assert_eq!(nombres, ["App", "Notas.lnk"]);
    assert!(apps.iter().all(|a| a.activo));

    gestor.cambiar_arranque("run:App", false).unwrap();
    let apps = gestor.arranque().unwrap();
    assert!(!apps[0].activo);
    assert!(apps[1].activo);
    let aprobado = registro.leer(APROBADO_RUN, "App").unwrap().unwrap();
    assert_eq!(aprobado.datos[0], 3);
    assert_eq!(gestor.estado().unwrap().arranque.len(), 1);
    let previa = gestor.vista_previa_todo().unwrap();
    assert!(!previa.pide_permiso);
    assert!(previa.cambios.iter().any(|c| c.contains("Startup   App starts again")));

    gestor.cambiar_arranque("carpeta:Notas.lnk", false).unwrap();
    assert!(!gestor.arranque().unwrap()[1].activo);
    assert_eq!(gestor.estado().unwrap().arranque.len(), 2);

    gestor.restaurar_todo().unwrap();
    assert!(gestor.arranque().unwrap().iter().all(|a| a.activo));
    assert_eq!(registro.leer(APROBADO_RUN, "App").unwrap(), None);
    assert!(gestor.estado().unwrap().arranque.is_empty());
    assert!(!prueba.carpeta.join("state.json").exists());
    assert!(!gestor.archivo_restaurar().exists());
}

#[test]
fn la_vista_previa_tambien_muestra_ifeo_y_tareas() {
    let prueba = Prueba::nueva("previa-admin");
    let gestor = prueba.gestor();
    let argus = prueba.programa("taskmgr", "Argus");
    let pedido = Pedido {
        pieza: prueba.pieza("taskmgr"),
        conector: Some(argus.clone()),
        opciones: opciones(&["reemplazar"], false),
    };
    let previa = gestor.vista_previa(&[pedido]).unwrap();
    assert!(previa.pide_permiso);
    assert!(
        previa.cambios.iter().any(|c| c.contains("taskmgr.exe opens with Argus")),
        "{:?}",
        previa.cambios
    );
    assert!(
        previa
            .cambios
            .iter()
            .any(|c| c.contains("Image File Execution Options\\taskmgr.exe\\Debugger")),
        "{:?}",
        previa.cambios
    );
    assert!(previa.cambios.iter().any(|c| c.contains("trigger.exe")), "{:?}", previa.cambios);
    assert_eq!(prueba.permisos(), 0);
    assert!(prueba.servicios.0.ifeo.lock().unwrap().is_empty());

    let pieza = prueba.pieza("telemetria");
    let tarea = pieza.tareas[0].clone();
    prueba.servicios.0.tareas.lock().unwrap().insert(tarea.clone(), true);
    prueba.servicios.0.estado.lock().unwrap().insert("DiagTrack".into(), (AUTOMATICO, true));
    let telemetria = Pedido { pieza, conector: None, opciones: opciones(&[], true) };
    let previa = gestor.vista_previa(&[telemetria]).unwrap();
    assert!(previa.pide_permiso);
    assert!(
        previa.cambios.iter().any(|c| c.contains(&format!("Task      {tarea} is disabled"))),
        "{:?}",
        previa.cambios
    );
    assert!(
        previa.cambios.iter().any(|c| c.contains("Service   DiagTrack stops")),
        "{:?}",
        previa.cambios
    );
    assert_eq!(prueba.permisos(), 0);

    // Si otro programa ya reemplaza el .exe, la vista previa lo avisa.
    prueba.servicios.0.ifeo.lock().unwrap().insert("taskmgr.exe".into(), "ajeno".into());
    let pedido = Pedido {
        pieza: prueba.pieza("taskmgr"),
        conector: Some(argus),
        opciones: opciones(&["reemplazar"], false),
    };
    let previa = gestor.vista_previa(&[pedido]).unwrap();
    assert!(previa.cambios.iter().any(|c| c.contains("Conflict")), "{:?}", previa.cambios);
    assert!(!previa.cambios.iter().any(|c| c.contains("opens with Argus")), "{:?}", previa.cambios);
}

#[test]
fn un_ifeo_sin_bandera_se_detecta_y_se_repara() {
    let prueba = Prueba::nueva("ifeo-viejo");
    let argus = prueba.programa("taskmgr", "Argus");
    let reemplazar = opciones(&["reemplazar"], false);
    prueba.poner("taskmgr", Some(&argus), &reemplazar).unwrap();
    let nuevo = prueba.servicios.0.ifeo.lock().unwrap()["taskmgr.exe"].clone();
    let trigger = std::env::var("ProgramFiles").unwrap() + r"\Brickslap\trigger.exe";
    let viejo = format!("\"{}\" \"{}\"", trigger, prueba.carpeta.join("Argus.exe").display());
    assert_ne!(nuevo, viejo);

    // Como quedó una instalación anterior: el Debugger guardado y el real son el viejo,
    // sin `--trigger`, que Windows pasaba a la app y abría la ventana de Brickslap.
    prueba.servicios.0.ifeo.lock().unwrap().insert("taskmgr.exe".into(), viejo.clone());
    let archivo = prueba.carpeta.join("state.json");
    let mut estado: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&archivo).unwrap()).unwrap();
    estado["activos"]["taskmgr"]["ifeo"]["despues"] = serde_json::Value::String(viejo.clone());
    fs::write(&archivo, serde_json::to_vec_pretty(&estado).unwrap()).unwrap();
    assert!(prueba.problema("taskmgr").unwrap().contains("out of date"));

    // Repair vuelve a aplicar: queda el valor nuevo y se puede deshacer sin perder el original.
    prueba.poner("taskmgr", Some(&argus), &reemplazar).unwrap();
    assert_eq!(prueba.servicios.0.ifeo.lock().unwrap()["taskmgr.exe"], nuevo);
    assert!(nuevo.contains(&format!(" {} ", brickslap_core::trigger::ARGUMENTO)));
    assert_eq!(prueba.problema("taskmgr"), None);
    assert_eq!(prueba.activo("taskmgr").unwrap().ifeo.unwrap().antes, None);

    prueba.sacar("taskmgr").unwrap();
    assert!(prueba.servicios.0.ifeo.lock().unwrap().is_empty());
    assert!(prueba.limpio());
}
