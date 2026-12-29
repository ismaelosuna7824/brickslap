//! Lo que es del equipo y no del usuario: servicios y políticas de Windows. Verlos no pide nada;
//! cambiarlos pide administrador.
//!
//! La app nunca corre elevada. Para cambiar algo abre una copia suya con permiso
//! (`--admin orden…`) que hace solo eso y termina.

use crate::conector::{self, entre_comillas};
use crate::registro::{self, Registro, Valor, ancho};
use crate::{Programa, procesos};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use std::{fs, io};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_CANCELLED, ERROR_DEPENDENT_SERVICES_RUNNING, ERROR_MORE_DATA,
    ERROR_SERVICE_DOES_NOT_EXIST, ERROR_SERVICE_NOT_ACTIVE, ERROR_SERVICE_REQUEST_TIMEOUT,
};
use windows_sys::Win32::System::Registry::REG_DWORD;
use windows_sys::Win32::System::Services::*;
use windows_sys::Win32::System::SystemServices::SERVICE_USERSERVICE_INSTANCE;
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
use windows_sys::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};
use windows_sys::Win32::UI::Shell::{
    SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW, SW_HIDE};

pub const ARGUMENTO: &str = "--admin";
/// Antes de las órdenes: si una falla, se deshace solo esa.
const SEGUIR: &str = "seguir";
/// Las políticas y las novedades que Windows activa de a poco. La copia con permiso no escribe en
/// ningún otro lado.
const PERMITIDAS: &[&str] = &[
    r"SOFTWARE\Policies\",
    r"SYSTEM\CurrentControlSet\Control\FeatureManagement\Overrides\8\",
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\Paint",
];

/// Lo que puede cambiar una pieza en la configuración del usuario: políticas y preferencias de
/// Explorer, sugerencias y notificaciones. Nada de arranque ni de asociaciones de archivos.
const PERMITIDAS_USUARIO: &[&str] = &[
    r"Software\Policies\Microsoft\Windows\",
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced",
    r"Software\Microsoft\Windows\CurrentVersion\Policies\Explorer",
    r"Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager",
    r"Software\Microsoft\Windows\CurrentVersion\UserProfileEngagement",
    r"Software\Microsoft\Windows\CurrentVersion\SearchSettings",
    r"Software\Microsoft\Windows\CurrentVersion\SystemSettings\AccountNotifications",
    r"Software\Microsoft\Windows\CurrentVersion\Notifications\Settings\",
    r"Software\Microsoft\Windows\CurrentVersion\Mobility",
    r"Software\Microsoft\Windows\CurrentVersion\CDP",
    r"Software\Microsoft\Windows\CurrentVersion\AdvertisingInfo",
    r"Software\Microsoft\Windows\CurrentVersion\Privacy",
    r"Software\Classes\CLSID\{f874310e-b6b7-47dc-bc84-b9e6b38f5903}",
    r"Software\Classes\CLSID\{e88865ea-0e1c-4e20-9aa6-edcd0212c87c}",
];

/// Lo que Windows mira antes de abrir un .exe. Solo tocamos `Debugger`, para cambiar el
/// programa por otro.
const IFEO: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options";

pub(crate) fn clave_ifeo(exe: &str) -> String {
    format!(r"{IFEO}\{exe}")
}
/// Un nombre de tarea programada de Windows, con su carpeta.
pub(crate) fn tarea_valida(nombre: &str) -> bool {
    nombre.starts_with('\\')
        && nombre.len() <= 512
        && nombre.len() > 1
        && !nombre.contains(['"', '=', '\n', '\r', '\0'])
}

/// Un nombre de .exe que tiene sentido en IFEO y que Windows no necesita para arrancar.
pub(crate) fn exe_valido(exe: &str) -> bool {
    let exe = exe.to_lowercase();
    exe.len() > 4
        && exe.len() <= 64
        && exe.ends_with(".exe")
        && !exe.contains(['\\', '/', '"', '=', '\n', '\r', '*', '?', '<', '>', '|'])
        && !procesos::protegido(&exe)
}

/// El lanzador que Windows abre en lugar del .exe reemplazado. Vive en Program Files para que
/// lo puedan abrir todas las cuentas; lo copia la copia con permiso al instalar el reemplazo.
pub(crate) fn ruta_trigger() -> io::Result<PathBuf> {
    let base = std::env::var_os("ProgramFiles")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("The ProgramFiles variable is missing."))?;
    Ok(base.join("Brickslap").join("trigger.exe"))
}

/// El valor de `Debugger` que Windows antepone a la línea de comandos original. Windows le
/// agrega al final la ruta del .exe reemplazado y sus argumentos, por eso el lanzador recibe
/// primero el reemplazo y después el original.
pub(crate) fn valor_ifeo(trigger: &Path, programa: &Path) -> String {
    format!("\"{}\" {} \"{}\"", trigger.display(), crate::trigger::ARGUMENTO, programa.display())
}

fn copiar_trigger() -> io::Result<()> {
    let destino = ruta_trigger()?;
    let origen = std::env::current_exe()?;
    if let (Ok(a), Ok(b)) = (fs::metadata(&destino), fs::metadata(&origen))
        && a.len() == b.len()
        && a.modified().ok() >= b.modified().ok()
    {
        return Ok(());
    }
    if let Some(carpeta) = destino.parent() {
        fs::create_dir_all(carpeta)?;
    }
    let temporal = destino.with_file_name("trigger.new.exe");
    fs::copy(&origen, &temporal)?;
    match fs::rename(&temporal, &destino) {
        Ok(()) => Ok(()),
        Err(error) => {
            let _ = fs::remove_file(&temporal);
            if destino.exists() { Ok(()) } else { Err(error) }
        }
    }
}

fn leer_ifeo(exe: &str) -> io::Result<Option<String>> {
    let registro = Registro::equipo();
    let clave = clave_ifeo(exe);
    if registro.leer(&clave, "UseFilter")?.is_some() || !registro.subclaves(&clave)?.is_empty() {
        return Err(io::Error::other(format!("Another program already controls how {exe} opens.")));
    }
    match registro.leer(&clave, "Debugger")? {
        None => Ok(None),
        Some(valor) => registro::texto_sz(&valor)
            .map(Some)
            .ok_or_else(|| io::Error::other(format!("Another program already replaces {exe}."))),
    }
}

fn escribir_ifeo(exe: &str, valor: Option<&str>) -> io::Result<()> {
    let registro = Registro::equipo();
    let clave = clave_ifeo(exe);
    match valor {
        Some(texto) => registro.escribir(&clave, "Debugger", &Valor::texto(texto)),
        None => {
            registro.borrar_valor(&clave, "Debugger")?;
            registro.borrar_si_vacia(&clave)
        }
    }
}

/// Los que conviene avisar antes de apagar, con el motivo. No bloquea: Windows decide si lo deja.
const AVISOS: &[(&str, &[&str])] = &[
    (
        "Windows needs it to start and sign in",
        &[
            "appinfo",
            "appreadiness",
            "appxsvc",
            "bdesvc",
            "brokerinfrastructure",
            "camsvc",
            "clipsvc",
            "coremessagingregistrar",
            "cryptsvc",
            "dcomlaunch",
            "deviceinstall",
            "eventlog",
            "eventsystem",
            "gpsvc",
            "keyiso",
            "lsm",
            "msiserver",
            "ngcctnrsvc",
            "ngcsvc",
            "plugplay",
            "power",
            "profsvc",
            "rpceptmapper",
            "rpcss",
            "samss",
            "schedule",
            "sens",
            "sppsvc",
            "staterepository",
            "systemeventsbroker",
            "textinputmanagementservice",
            "timebrokersvc",
            "tokenbroker",
            "trustedinstaller",
            "usermanager",
            "vaultsvc",
            "winmgmt",
        ],
    ),
    (
        "Without it there is no network or sound",
        &[
            "audioendpointbuilder",
            "audiosrv",
            "dhcp",
            "dnscache",
            "netprofm",
            "nlasvc",
            "nsi",
            "wcmsvc",
        ],
    ),
    (
        "Protects or updates your PC",
        &[
            "bfe",
            "mdcoresvc",
            "mpssvc",
            "securityhealthservice",
            "sense",
            "sgrmbroker",
            "usosvc",
            "waasmedicsvc",
            "wdnissvc",
            "webthreatdefsvc",
            "windefend",
            "wscsvc",
            "wuauserv",
        ],
    ),
];

/// Por qué conviene avisar antes de apagar este servicio, si aplica.
pub fn motivo(nombre: &str) -> Option<&'static str> {
    let nombre = nombre.to_lowercase();
    AVISOS.iter().find(|(_, nombres)| nombres.contains(&nombre.as_str())).map(|(m, _)| *m)
}

#[derive(Clone, Debug)]
pub struct Servicio {
    pub nombre: String,
    pub visible: String,
    /// 0 si está detenido.
    pub pid: u32,
}

/// Lo que no cambia seguido y cuesta más preguntar.
pub struct Detalle {
    pub inicio: Inicio,
    pub descripcion: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Inicio {
    Automatico,
    Manual,
    Deshabilitado,
}

/// Cómo estaba un servicio antes de tocarlo.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Antes {
    pub nombre: String,
    pub inicio: u32,
    pub corriendo: bool,
}

impl Antes {
    pub fn apagado(&self) -> bool {
        self.inicio == SERVICE_DISABLED && !self.corriendo
    }
}

/// Un número de la configuración de Windows y el valor que queremos. Con `usuario` va a
/// `HKEY_CURRENT_USER`; sin él, al equipo.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ajuste {
    pub clave: String,
    pub nombre: String,
    pub valor: u32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub usuario: bool,
}

impl Ajuste {
    pub fn permitido(&self) -> bool {
        let empieza = |rama: &&str| {
            self.clave.get(..rama.len()).is_some_and(|inicio| inicio.eq_ignore_ascii_case(rama))
        };
        let permitidas = match self.usuario {
            true => PERMITIDAS_USUARIO,
            false => PERMITIDAS,
        };
        permitidas.iter().any(empieza)
            && !self.clave.contains(['"', '=', '\n'])
            && !self.nombre.is_empty()
            && !self.nombre.contains(['"', '=', '\n'])
    }
}

/// Cómo estaba un ajuste antes de tocarlo.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AjusteAntes {
    pub ajuste: Ajuste,
    pub antes: Option<u32>,
}
/// Cómo estaba el Debugger de un .exe antes de que lo cambiáramos.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IfeoAntes {
    pub exe: String,
    pub antes: Option<String>,
    /// El valor que escribimos nosotros.
    pub despues: String,
}

/// Cómo estaba una tarea programada antes de apagarla.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TareaAntes {
    pub nombre: String,
    pub antes: bool,
    pub despues: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Orden {
    Apagar(String),
    Restaurar(Antes),
    Ajustar(Ajuste),
    Devolver(AjusteAntes),
    Ifeo { exe: String, antes: Option<String>, despues: String },
    DevolverIfeo(IfeoAntes),
    Tarea { nombre: String, antes: bool, despues: bool },
    DevolverTarea(TareaAntes),
}

fn hexadecimal(texto: &str) -> String {
    texto.bytes().map(|b| format!("{b:02x}")).collect()
}

fn un_hexadecimal(texto: &str) -> Option<String> {
    if !texto.len().is_multiple_of(2) {
        return None;
    }
    let bytes: Option<Vec<u8>> = (0..texto.len() / 2)
        .map(|i| u8::from_str_radix(texto.get(i * 2..i * 2 + 2)?, 16).ok())
        .collect();
    String::from_utf8(bytes?).ok()
}

fn codificar(texto: Option<&str>) -> String {
    match texto {
        None => "-".to_owned(),
        Some(texto) => hexadecimal(texto),
    }
}

fn decodificar(texto: &str) -> Option<Option<String>> {
    if texto == "-" { Some(None) } else { un_hexadecimal(texto).map(Some) }
}

impl Orden {
    fn escribir(&self) -> String {
        let ajuste = |a: &Ajuste| format!("{}={}={}", a.valor, a.nombre, a.clave);
        match self {
            Self::Apagar(nombre) => format!("apagar={nombre}"),
            Self::Restaurar(Antes { nombre, inicio, corriendo }) => {
                format!("restaurar={inicio}={}={nombre}", u8::from(*corriendo))
            }
            Self::Ajustar(a) => format!("ajustar={}", ajuste(a)),
            Self::Devolver(a) => {
                let antes = a.antes.map_or("-".to_owned(), |antes| antes.to_string());
                format!("devolver={antes}={}", ajuste(&a.ajuste))
            }
            Self::Ifeo { exe, antes, despues } => {
                format!("ifeo={exe}={}={}", codificar(antes.as_deref()), codificar(Some(despues)))
            }
            Self::DevolverIfeo(a) => {
                format!(
                    "devolver-ifeo={}={}={}",
                    a.exe,
                    codificar(a.antes.as_deref()),
                    codificar(Some(&a.despues))
                )
            }
            Self::Tarea { nombre, antes, despues } => {
                format!("tarea={}={}={}", u8::from(*antes), u8::from(*despues), hexadecimal(nombre))
            }
            Self::DevolverTarea(a) => {
                format!(
                    "devolver-tarea={}={}={}",
                    u8::from(a.antes),
                    u8::from(a.despues),
                    hexadecimal(&a.nombre)
                )
            }
        }
    }

    /// Lo lee la copia con permiso de administrador, así que desconfía de todo.
    fn leer(texto: &str) -> io::Result<Self> {
        let ajuste = |texto: &str| {
            let mut partes = texto.splitn(3, '=');
            let valor = partes.next()?.parse().ok()?;
            let nombre = partes.next()?.to_owned();
            Some(Ajuste { valor, nombre, clave: partes.next()?.to_owned(), usuario: false })
        };
        let leer = || {
            let (que, resto) = texto.split_once('=')?;
            Some(match que {
                "apagar" => Self::Apagar(resto.to_owned()),
                "restaurar" => {
                    let mut partes = resto.splitn(3, '=');
                    let inicio = partes.next()?.parse().ok()?;
                    if !(SERVICE_AUTO_START..=SERVICE_DISABLED).contains(&inicio) {
                        return None;
                    }
                    let corriendo = partes.next()? == "1";
                    Self::Restaurar(Antes { inicio, corriendo, nombre: partes.next()?.to_owned() })
                }
                "ajustar" => Self::Ajustar(ajuste(resto)?),
                "devolver" => {
                    let (antes, resto) = resto.split_once('=')?;
                    let antes = if antes == "-" { None } else { Some(antes.parse().ok()?) };
                    Self::Devolver(AjusteAntes { ajuste: ajuste(resto)?, antes })
                }
                "tarea" | "devolver-tarea" => {
                    let mut partes = resto.splitn(3, '=');
                    let antes = match partes.next()? {
                        "0" => false,
                        "1" => true,
                        _ => return None,
                    };
                    let despues = match partes.next()? {
                        "0" => false,
                        "1" => true,
                        _ => return None,
                    };
                    let nombre = un_hexadecimal(partes.next()?)?;
                    let tarea = TareaAntes { nombre, antes, despues };
                    if que == "tarea" {
                        Self::Tarea {
                            nombre: tarea.nombre,
                            antes: tarea.antes,
                            despues: tarea.despues,
                        }
                    } else {
                        Self::DevolverTarea(tarea)
                    }
                }
                "ifeo" | "devolver-ifeo" => {
                    let mut partes = resto.splitn(3, '=');
                    let exe = partes.next()?.to_owned();
                    let antes = decodificar(partes.next()?)?;
                    let despues = match decodificar(partes.next()?)? {
                        Some(despues) => despues,
                        None => return None,
                    };
                    let ifeo = IfeoAntes { exe, antes, despues };
                    if que == "ifeo" {
                        Self::Ifeo { exe: ifeo.exe, antes: ifeo.antes, despues: ifeo.despues }
                    } else {
                        Self::DevolverIfeo(ifeo)
                    }
                }
                _ => return None,
            })
        };
        let orden = leer().ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        let permitida = match &orden {
            Self::Apagar(nombre) | Self::Restaurar(Antes { nombre, .. }) => !nombre.is_empty(),
            Self::Ajustar(a) | Self::Devolver(AjusteAntes { ajuste: a, .. }) => a.permitido(),
            Self::Ifeo { exe, despues, .. } => exe_valido(exe) && !despues.is_empty(),
            Self::DevolverIfeo(a) => exe_valido(&a.exe) && !a.despues.is_empty(),
            Self::Tarea { nombre, .. } => tarea_valida(nombre),
            Self::DevolverTarea(a) => tarea_valida(&a.nombre),
        };
        if permitida { Ok(orden) } else { Err(io::ErrorKind::PermissionDenied.into()) }
    }

    /// La hace y devuelve la que la deshace.
    fn cumplir(&self) -> io::Result<Self> {
        match self {
            Self::Apagar(nombre) | Self::Restaurar(Antes { nombre, .. }) => {
                let servicio = Abierto::nuevo(nombre, PERMISOS)?;
                let vuelta = Self::Restaurar(servicio.estado(nombre)?);
                let resultado = match self {
                    Self::Restaurar(antes) => servicio.restaurar(antes),
                    _ => servicio.apagar(),
                };
                if let Err(error) = resultado {
                    if let Self::Restaurar(antes) = &vuelta {
                        // Se informa el primer error; deshacer es lo mejor que queda por hacer.
                        let _ = servicio.restaurar(antes);
                    }
                    return Err(error);
                }
                Ok(vuelta)
            }
            Self::Ajustar(ajuste) => {
                let antes = leer_ajuste(ajuste)?;
                escribir_ajuste(ajuste, Some(ajuste.valor))?;
                Ok(Self::Devolver(AjusteAntes { ajuste: ajuste.clone(), antes }))
            }
            Self::Devolver(AjusteAntes { ajuste, antes }) => {
                // Si otro la cambió después, ahora es suya.
                if leer_ajuste(ajuste)? == Some(ajuste.valor) {
                    escribir_ajuste(ajuste, *antes)?;
                }
                Ok(Self::Ajustar(ajuste.clone()))
            }
            Self::Ifeo { exe, antes, despues } => {
                if leer_ifeo(exe)? != *antes {
                    return Err(io::Error::other(format!(
                        "Another program changed how {exe} opens."
                    )));
                }
                copiar_trigger()?;
                escribir_ifeo(exe, Some(despues))?;
                Ok(Self::DevolverIfeo(IfeoAntes {
                    exe: exe.clone(),
                    antes: antes.clone(),
                    despues: despues.clone(),
                }))
            }
            Self::DevolverIfeo(a) => {
                if leer_ifeo(&a.exe)? == Some(a.despues.clone()) {
                    escribir_ifeo(&a.exe, a.antes.as_deref())?;
                }
                Ok(Self::Ifeo {
                    exe: a.exe.clone(),
                    antes: a.antes.clone(),
                    despues: a.despues.clone(),
                })
            }
            Self::Tarea { nombre, antes, despues } => {
                if consultar_tarea(nombre)? != Some(*antes) {
                    return Err(io::Error::other(format!(
                        "Another program changed the {nombre} task."
                    )));
                }
                cambiar_tarea(nombre, *despues)?;
                Ok(Self::DevolverTarea(TareaAntes {
                    nombre: nombre.clone(),
                    antes: *antes,
                    despues: *despues,
                }))
            }
            Self::DevolverTarea(a) => {
                if consultar_tarea(&a.nombre)? == Some(a.despues) {
                    cambiar_tarea(&a.nombre, a.antes)?;
                }
                Ok(Self::Tarea { nombre: a.nombre.clone(), antes: a.antes, despues: a.despues })
            }
        }
    }
}

/// `Some(activa)` si la tarea existe; `None` si no está o no se puede leer.
fn consultar_tarea(nombre: &str) -> io::Result<Option<bool>> {
    let salida = Command::new("schtasks")
        .args(["/Query", "/TN", nombre, "/XML"])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .output()?;
    if !salida.status.success() {
        return Ok(None);
    }
    let texto = String::from_utf8_lossy(&salida.stdout);
    Ok(Some(!texto.contains("<Enabled>false</Enabled>")))
}

fn cambiar_tarea(nombre: &str, activa: bool) -> io::Result<()> {
    let accion = match activa {
        true => "/Enable",
        false => "/Disable",
    };
    let salida = Command::new("schtasks")
        .args(["/Change", "/TN", nombre, accion])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .output()?;
    if salida.status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "Windows wouldn't change the {nombre} task. Administrator permission may be needed."
        )))
    }
}

const PERMISOS: u32 = SERVICE_QUERY_CONFIG
    | SERVICE_QUERY_STATUS
    | SERVICE_CHANGE_CONFIG
    | SERVICE_ENUMERATE_DEPENDENTS
    | SERVICE_START
    | SERVICE_STOP;

fn leer_ajuste(ajuste: &Ajuste) -> io::Result<Option<u32>> {
    debug_assert!(!ajuste.usuario, "los ajustes del usuario van por Respaldo");
    let Some(valor) = Registro::equipo().leer(&ajuste.clave, &ajuste.nombre)? else {
        return Ok(None);
    };
    match (valor.tipo, <[u8; 4]>::try_from(valor.datos)) {
        (REG_DWORD, Ok(datos)) => Ok(Some(u32::from_le_bytes(datos))),
        _ => Err(io::Error::other(format!("{} isn't a number.", ajuste.nombre))),
    }
}

fn escribir_ajuste(ajuste: &Ajuste, valor: Option<u32>) -> io::Result<()> {
    debug_assert!(!ajuste.usuario, "los ajustes del usuario van por Respaldo");
    let equipo = Registro::equipo();
    match valor {
        Some(valor) => {
            let valor = Valor { tipo: REG_DWORD, datos: valor.to_le_bytes().to_vec() };
            equipo.escribir(&ajuste.clave, &ajuste.nombre, &valor)
        }
        None => {
            equipo.borrar_valor(&ajuste.clave, &ajuste.nombre)?;
            equipo.borrar_si_vacia(&ajuste.clave)
        }
    }
}

/// Quien ve y cambia los servicios y los ajustes; en las pruebas es uno de mentira.
pub trait Control: Send + Sync {
    /// `None` si no existe.
    fn consultar(&self, nombre: &str) -> io::Result<Option<Antes>>;
    /// El valor actual, o `None` si no está puesto.
    fn consultar_ajuste(&self, ajuste: &Ajuste) -> io::Result<Option<u32>>;
    /// Los que están corriendo y dejarían de hacerlo sin él, en el orden en que hay que detenerlos.
    fn dependientes(&self, nombre: &str) -> io::Result<Vec<String>>;
    /// Todas o ninguna; con `seguir`, las que se puedan.
    fn ordenar(&self, ordenes: &[Orden], seguir: bool) -> io::Result<()>;
    /// Cierra lo que haya abierto de estos procesos y clases de ventana.
    fn cerrar(&self, procesos: &[String], ventanas: &[String]) -> io::Result<()>;
    /// Hace que la barra de tareas vuelva a leer sus íconos fijados.
    fn refrescar_barra(&self);
    /// Lo abre si ninguno de sus procesos está abierto.
    fn abrir(&self, programa: &Programa) -> io::Result<()>;
    /// Le pide que se cierre o, si no sabe hacerlo, termina sus procesos.
    fn despedir(&self, programa: &Programa) -> io::Result<()>;
    /// El Debugger de IFEO de un .exe, si hay uno. Falla si otro programa ya lo controla.
    fn consultar_ifeo(&self, exe: &str) -> io::Result<Option<String>>;
    /// `Some(activa)` si la tarea programada existe.
    fn consultar_tarea(&self, nombre: &str) -> io::Result<Option<bool>>;
    /// Si la barra de tareas de Explorer sigue a la vista.
    fn barra_visible(&self) -> io::Result<bool>;
    /// Si el lanzador de IFEO está copiado en Program Files.
    fn trigger_presente(&self) -> bool;
}

/// El de verdad: consulta sin permisos y pide administrador para cambiar.
pub struct ConPermiso {
    pub programa: PathBuf,
}

impl Control for ConPermiso {
    fn consultar(&self, nombre: &str) -> io::Result<Option<Antes>> {
        match Abierto::nuevo(nombre, SERVICE_QUERY_CONFIG | SERVICE_QUERY_STATUS) {
            Ok(servicio) => servicio.estado(nombre).map(Some),
            Err(error) if es(&error, ERROR_SERVICE_DOES_NOT_EXIST) => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn consultar_ajuste(&self, ajuste: &Ajuste) -> io::Result<Option<u32>> {
        leer_ajuste(ajuste)
    }

    fn cerrar(&self, procesos: &[String], ventanas: &[String]) -> io::Result<()> {
        procesos::cerrar_ventanas(ventanas);
        if procesos.is_empty() {
            return Ok(());
        }
        for proceso in procesos::listar()?.iter().filter(|p| procesos.iter().any(|n| p.es(n))) {
            // El que no se deja cerrar ahora ya no se abre la próxima vez.
            let _ = proceso.cerrar();
        }
        Ok(())
    }

    fn refrescar_barra(&self) {
        procesos::refrescar_barra();
    }

    fn abrir(&self, programa: &Programa) -> io::Result<()> {
        if procesos::listar()?.iter().any(|p| programa.procesos.iter().any(|n| p.es(n))) {
            return Ok(());
        }
        procesos::abrir(&programa.ruta, &entre_comillas(&programa.argumentos, ""))
    }

    fn despedir(&self, programa: &Programa) -> io::Result<()> {
        if programa.cerrar.is_empty() || !conector::existe(&programa.ruta) {
            return self.cerrar(&programa.procesos, &[]);
        }
        procesos::abrir(&programa.ruta, &entre_comillas(&programa.cerrar, ""))
    }
    fn consultar_ifeo(&self, exe: &str) -> io::Result<Option<String>> {
        leer_ifeo(exe)
    }

    fn consultar_tarea(&self, nombre: &str) -> io::Result<Option<bool>> {
        consultar_tarea(nombre)
    }

    fn barra_visible(&self) -> io::Result<bool> {
        procesos::barra_visible()
    }

    fn trigger_presente(&self) -> bool {
        ruta_trigger().is_ok_and(|ruta| ruta.exists())
    }

    fn dependientes(&self, nombre: &str) -> io::Result<Vec<String>> {
        match Abierto::nuevo(nombre, SERVICE_ENUMERATE_DEPENDENTS) {
            // Unos pocos no se dejan ver; la copia con permiso lo vuelve a mirar antes de apagar.
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => Ok(Vec::new()),
            servicio => servicio?.dependientes(),
        }
    }

    fn ordenar(&self, ordenes: &[Orden], seguir: bool) -> io::Result<()> {
        let seguir = seguir.then(|| SEGUIR.to_owned());
        let ordenes: Vec<_> =
            seguir.into_iter().chain(ordenes.iter().map(Orden::escribir)).collect();
        if ordenes.iter().any(|o| o.contains('"')) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let argumentos: Vec<_> = ordenes.iter().map(|o| format!("\"{o}\"")).collect();
        let argumentos = ancho(&format!("{ARGUMENTO} {}", argumentos.join(" ")));
        let programa = ancho(&self.programa.display().to_string());
        let verbo = ancho("runas");
        let mut pedido = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
            lpVerb: verbo.as_ptr(),
            lpFile: programa.as_ptr(),
            lpParameters: argumentos.as_ptr(),
            nShow: SW_HIDE,
            ..Default::default()
        };
        if unsafe { ShellExecuteExW(&mut pedido) } == 0 {
            let error = io::Error::last_os_error();
            return Err(match es(&error, ERROR_CANCELLED) {
                true => io::Error::other("Administrator permission is needed."),
                false => error,
            });
        }
        let mut codigo = 1;
        unsafe {
            WaitForSingleObject(pedido.hProcess, INFINITE);
            GetExitCodeProcess(pedido.hProcess, &mut codigo);
            CloseHandle(pedido.hProcess);
        }
        match codigo {
            0 => Ok(()),
            codigo => Err(io::Error::from_raw_os_error(codigo as i32)),
        }
    }
}

/// Lo que hace la copia con permiso. Devuelve el código de salida.
pub fn cumplir(argumentos: impl Iterator<Item = String>) -> i32 {
    let cumplir = || {
        let mut argumentos = argumentos.peekable();
        let seguir = argumentos.next_if(|a| a == SEGUIR).is_some();
        let ordenes = argumentos.map(|a| Orden::leer(&a)).collect::<io::Result<Vec<_>>>()?;
        let mut vueltas = Vec::new();
        for orden in &ordenes {
            match orden.cumplir() {
                Ok(vuelta) => vueltas.push(vuelta),
                Err(_) if seguir => {}
                Err(error) => {
                    for vuelta in vueltas.iter().rev() {
                        let _ = vuelta.cumplir();
                    }
                    return Err(error);
                }
            }
        }
        // Uno que depende de otro no arranca hasta que los dos volvieron a estar habilitados.
        for orden in &ordenes {
            if let Orden::Restaurar(antes) = orden
                && antes.corriendo
            {
                let _ = Abierto::nuevo(&antes.nombre, SERVICE_START).map(|s| s.arrancar());
            }
        }
        Ok(())
    };
    match cumplir() {
        Ok(()) => 0,
        Err(error) => error.raw_os_error().unwrap_or(1),
    }
}

fn es(error: &io::Error, codigo: u32) -> bool {
    error.raw_os_error() == Some(codigo as i32)
}

fn bien(resultado: i32) -> io::Result<()> {
    if resultado == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

struct Manija(SC_HANDLE);

impl Drop for Manija {
    fn drop(&mut self) {
        unsafe { CloseServiceHandle(self.0) };
    }
}

fn administrador(permisos: u32) -> io::Result<Manija> {
    match unsafe { OpenSCManagerW(null(), null(), permisos) } {
        nulo if nulo.is_null() => Err(io::Error::last_os_error()),
        manija => Ok(Manija(manija)),
    }
}

struct Abierto(Manija);

impl Abierto {
    fn nuevo(nombre: &str, permisos: u32) -> io::Result<Self> {
        let todos = administrador(SC_MANAGER_CONNECT)?;
        match unsafe { OpenServiceW(todos.0, ancho(nombre).as_ptr(), permisos) } {
            nulo if nulo.is_null() => Err(io::Error::last_os_error()),
            manija => Ok(Self(Manija(manija))),
        }
    }

    fn manija(&self) -> SC_HANDLE {
        self.0.0
    }

    fn fase(&self) -> io::Result<u32> {
        let mut estado = SERVICE_STATUS_PROCESS::default();
        let largo = size_of::<SERVICE_STATUS_PROCESS>() as u32;
        bien(unsafe {
            QueryServiceStatusEx(
                self.manija(),
                SC_STATUS_PROCESS_INFO,
                (&raw mut estado).cast(),
                largo,
                &mut 0,
            )
        })?;
        Ok(estado.dwCurrentState)
    }

    fn estado(&self, nombre: &str) -> io::Result<Antes> {
        // 8 KiB es el máximo que devuelve Windows.
        let mut datos = [0u64; 1024];
        let config = datos.as_mut_ptr().cast::<QUERY_SERVICE_CONFIGW>();
        bien(unsafe {
            QueryServiceConfigW(self.manija(), config, size_of_val(&datos) as u32, &mut 0)
        })?;
        let config = unsafe { &*config };
        if config.dwServiceType & SERVICE_WIN32 == 0 {
            return Err(io::Error::other(format!("{nombre} is a driver, not a service.")));
        }
        Ok(Antes {
            nombre: nombre.to_owned(),
            inicio: config.dwStartType,
            corriendo: self.fase()? != SERVICE_STOPPED,
        })
    }

    fn inicio(&self, inicio: u32) -> io::Result<()> {
        bien(unsafe {
            ChangeServiceConfigW(
                self.manija(),
                SERVICE_NO_CHANGE,
                inicio,
                SERVICE_NO_CHANGE,
                null(),
                null(),
                null_mut(),
                null(),
                null(),
                null(),
                null(),
            )
        })
    }

    fn apagar(&self) -> io::Result<()> {
        if !self.dependientes()?.is_empty() {
            return Err(io::Error::from_raw_os_error(ERROR_DEPENDENT_SERVICES_RUNNING as i32));
        }
        // Primero deshabilitar: así nada lo vuelve a encender mientras se detiene.
        self.inicio(SERVICE_DISABLED)?;
        let mut estado = SERVICE_STATUS::default();
        match bien(unsafe { ControlService(self.manija(), SERVICE_CONTROL_STOP, &mut estado) }) {
            Err(error) if !es(&error, ERROR_SERVICE_NOT_ACTIVE) => return Err(error),
            _ => {}
        }
        let limite = Instant::now() + Duration::from_secs(20);
        while self.fase()? != SERVICE_STOPPED {
            if Instant::now() > limite {
                return Err(io::Error::from_raw_os_error(ERROR_SERVICE_REQUEST_TIMEOUT as i32));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Ok(())
    }

    fn restaurar(&self, antes: &Antes) -> io::Result<()> {
        self.inicio(antes.inicio)?;
        if antes.corriendo {
            self.arrancar();
        }
        Ok(())
    }

    /// Si ahora no arranca, ya quedó configurado para hacerlo cuando corresponda.
    fn arrancar(&self) {
        unsafe { StartServiceW(self.manija(), 0, null()) };
    }

    fn dependientes(&self) -> io::Result<Vec<String>> {
        let mut datos: Vec<u64> = Vec::new();
        loop {
            let (mut falta, mut cantidad) = (0, 0);
            let resultado = bien(unsafe {
                EnumDependentServicesW(
                    self.manija(),
                    SERVICE_ACTIVE,
                    datos.as_mut_ptr().cast(),
                    (datos.len() * 8) as u32,
                    &mut falta,
                    &mut cantidad,
                )
            });
            match resultado {
                Ok(()) => {}
                Err(error) if es(&error, ERROR_MORE_DATA) => {
                    datos.resize(falta as usize / 8 + 1, 0);
                    continue;
                }
                Err(error) => return Err(error),
            }
            let puntero = datos.as_ptr().cast::<ENUM_SERVICE_STATUSW>();
            return Ok((0..cantidad as usize)
                .map(|i| unsafe { texto((*puntero.add(i)).lpServiceName) })
                .collect());
        }
    }

    fn descripcion(&self) -> String {
        let mut datos = [0u64; 1024];
        let leida = bien(unsafe {
            QueryServiceConfig2W(
                self.manija(),
                SERVICE_CONFIG_DESCRIPTION,
                datos.as_mut_ptr().cast(),
                size_of_val(&datos) as u32,
                &mut 0,
            )
        });
        let descripcion = unsafe { &*datos.as_ptr().cast::<SERVICE_DESCRIPTIONW>() }.lpDescription;
        match leida {
            Ok(()) if !descripcion.is_null() => unsafe { texto(descripcion) },
            _ => String::new(),
        }
    }
}

/// Todos los servicios, menos las copias por usuario: su nombre cambia en cada sesión.
pub fn listar() -> io::Result<Vec<Servicio>> {
    let todos = administrador(SC_MANAGER_ENUMERATE_SERVICE)?;
    let mut servicios = Vec::new();
    let mut desde = 0;
    let mut datos = vec![0u64; 32 * 1024];
    loop {
        let mut cantidad = 0;
        let resultado = bien(unsafe {
            EnumServicesStatusExW(
                todos.0,
                SC_ENUM_PROCESS_INFO,
                SERVICE_WIN32,
                SERVICE_STATE_ALL,
                datos.as_mut_ptr().cast(),
                (datos.len() * 8) as u32,
                &mut 0,
                &mut cantidad,
                &mut desde,
                null(),
            )
        });
        let sigue = match resultado {
            Ok(()) => false,
            Err(error) if es(&error, ERROR_MORE_DATA) => true,
            Err(error) => return Err(error),
        };
        let parte = unsafe {
            std::slice::from_raw_parts(
                datos.as_ptr().cast::<ENUM_SERVICE_STATUS_PROCESSW>(),
                cantidad as usize,
            )
        };
        servicios.extend(
            parte
                .iter()
                .filter(|s| {
                    s.ServiceStatusProcess.dwServiceType & SERVICE_USERSERVICE_INSTANCE == 0
                })
                .map(|s| Servicio {
                    nombre: unsafe { texto(s.lpServiceName) },
                    visible: unsafe { texto(s.lpDisplayName) },
                    pid: s.ServiceStatusProcess.dwProcessId,
                }),
        );
        if !sigue {
            return Ok(servicios);
        }
    }
}

/// Por nombre de servicio. Los que no se dejan consultar no figuran.
pub fn detalles() -> io::Result<HashMap<String, Detalle>> {
    let detalle = |nombre: &str| {
        let servicio = Abierto::nuevo(nombre, SERVICE_QUERY_CONFIG | SERVICE_QUERY_STATUS).ok()?;
        let inicio = match servicio.estado(nombre).ok()?.inicio {
            SERVICE_DISABLED => Inicio::Deshabilitado,
            SERVICE_DEMAND_START => Inicio::Manual,
            _ => Inicio::Automatico,
        };
        Some(Detalle { inicio, descripcion: servicio.descripcion() })
    };
    let todos = listar()?.into_iter();
    Ok(todos.filter_map(|s| Some((s.nombre.clone(), detalle(&s.nombre)?))).collect())
}

/// Un aviso de Windows, para cuando no se puede abrir la ventana.
pub fn mostrar_error(titulo: &str, texto: &str) {
    let (titulo, texto) = (ancho(titulo), ancho(texto));
    unsafe { MessageBoxW(null_mut(), texto.as_ptr(), titulo.as_ptr(), MB_OK | MB_ICONERROR) };
}

/// # Safety
/// `puntero` termina en cero.
unsafe fn texto(puntero: *const u16) -> String {
    unsafe {
        let largo = (0..).take_while(|&i| *puntero.add(i) != 0).count();
        String::from_utf16_lossy(std::slice::from_raw_parts(puntero, largo))
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn las_ordenes_llegan_iguales() {
        let antes = Antes { nombre: "Steam = Client Service".into(), inicio: 3, corriendo: true };
        let ajuste = Ajuste {
            clave: r"SOFTWARE\Policies\Microsoft\Dsh".into(),
            usuario: false,
            nombre: "AllowNewsAndInterests".into(),
            valor: 0,
        };
        let ifeo = IfeoAntes {
            exe: "taskmgr.exe".into(),
            antes: Some(r#""C:\viejo.exe" --x"#.into()),
            despues: r#""C:\Program Files\Brickslap\trigger.exe" --trigger "C:\Argus\argus.exe""#
                .into(),
        };
        let ordenes = [
            Orden::Apagar("Con espacio".into()),
            Orden::Restaurar(antes),
            Orden::Ajustar(ajuste.clone()),
            Orden::Devolver(AjusteAntes { ajuste: ajuste.clone(), antes: None }),
            Orden::Devolver(AjusteAntes { ajuste, antes: Some(7) }),
            Orden::Ifeo {
                exe: ifeo.exe.clone(),
                antes: ifeo.antes.clone(),
                despues: ifeo.despues.clone(),
            },
            Orden::Ifeo { exe: "taskmgr.exe".into(), antes: None, despues: "valor".into() },
            Orden::DevolverIfeo(ifeo),
        ];
        for orden in ordenes {
            assert_eq!(Orden::leer(&orden.escribir()).unwrap(), orden);
        }
        for valida in ["apagar=WinDefend", "restaurar=4=0=RpcSs"] {
            assert!(Orden::leer(valida).is_ok(), "{valida}");
        }
        for mala in [
            "apagar=",
            "restaurar=0=1=x",
            "borrar=x",
            "apagar",
            r"ajustar=1=Shell=SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon",
            r"devolver=x=1=a=SOFTWARE\Policies\b",
            "ifeo=explorer.exe=2d=6162",
            "ifeo=taskmgr.exe=2d=6zz",
            "devolver-ifeo=winlogon.exe=2d=6162",
        ] {
            assert!(Orden::leer(mala).is_err(), "{mala}");
        }
    }

    #[test]
    fn consulta_servicios_reales_sin_permisos() {
        let control = ConPermiso { programa: PathBuf::new() };
        assert!(control.consultar("RpcSs").unwrap().unwrap().corriendo);
        assert_eq!(control.consultar("NoExisteEsteServicio").unwrap(), None);
        assert!(listar().unwrap().iter().any(|s| s.nombre == "RpcSs" && s.pid != 0));
        assert!(!control.dependientes("EventSystem").unwrap().is_empty());
        let detalles = detalles().unwrap();
        assert_eq!(detalles["RpcSs"].inicio, Inicio::Automatico);
        assert!(!detalles["RpcSs"].descripcion.is_empty());
    }
}
