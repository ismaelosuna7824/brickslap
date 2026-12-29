//! Apaga piezas de Windows, enchufa otros programas en su lugar y devuelve todo a como estaba.
//!
//! El motor no sabe nada de ninguna pieza en particular: qué servicios, ajustes y procesos usa
//! cada una, y qué programas la reemplazan, son datos (`parts/*.toml` y `connectors/*.toml`).
//!
//! Todo queda en la configuración de Windows. Nada nuestro sigue corriendo después del cambio.

mod barra;
pub mod catalogo;
pub mod conector;
pub mod pieza;
pub mod procesos;
pub mod registro;
pub mod sistema;
mod traspaso;
pub mod trigger;

use barra::Entrada;
use catalogo::Catalogo;
use conector::{Conector, entre_comillas};
use pieza::{Accion, Funcion, Pieza};
use procesos::Proceso;
use registro::{Escritura, Registro, Respaldo, Valor};
use serde::{Deserialize, Serialize};
use sistema::{
    Ajuste, AjusteAntes, Antes, ConPermiso, Control, IfeoAntes, Orden, Servicio, TareaAntes,
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use std::{fs, io};
use windows_sys::Win32::System::Registry::{REG_BINARY, REG_DWORD};
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};

const CARPETAS: &str = r"Software\Classes\Directory\shell";
const VERBO: &str = r"Software\Classes\Directory\shell\Brickslap";
/// El mismo, de cuando se llamaba Piezas: puede seguir puesto.
const VERBO_ANTERIOR: &str = r"Software\Classes\Directory\shell\Piezas";
const EXPLORAR: &str = r"Software\Classes\Directory\shell\explore";
/// La carpeta que abren el ícono del Explorador y Win + E.
const ICONO: &str = r"Software\Classes\CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}\shell\open";
const WIN_E: &str =
    r"Software\Classes\CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}\shell\opennewwindow";
const SESION: &str = r"Software\Microsoft\Windows NT\CurrentVersion\Winlogon";
const INICIO: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const APROBADO_RUN: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const APROBADO_CARPETA: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\StartupFolder";
const ARRANQUE_APAGADO: [u8; 12] = [3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
const ARRANQUE_ENCENDIDO: [u8; 12] = [2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];

/// Qué se le pide a una pieza.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Opciones {
    /// Ids de las funciones que pasan al reemplazo.
    pub funciones: BTreeSet<String>,
    /// Detener sus servicios y decirle a Windows que no la use.
    pub apagada: bool,
}

/// Una app que arranca al iniciar sesión.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Arranque {
    pub clave: String,
    pub nombre: String,
    pub comando: String,
    pub activo: bool,
}

/// Lo que se va a cambiar, para mostrarlo antes de pedir permiso.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VistaPrevia {
    pub cambios: Vec<String>,
    pub pide_permiso: bool,
}

/// Una pieza, el programa que la reemplaza (si hace falta uno) y qué hacer con ella.
#[derive(Clone)]
pub struct Pedido {
    pub pieza: Pieza,
    pub conector: Option<Conector>,
    pub opciones: Opciones,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Programa {
    pub conector: String,
    pub nombre: String,
    pub ruta: PathBuf,
    pub argumentos: Vec<String>,
    #[serde(default)]
    pub aumid: Option<String>,
    /// Nunca vacío; el principal primero.
    pub procesos: Vec<String>,
    #[serde(default)]
    pub cerrar: Vec<String>,
    pub residente: bool,
}

/// El ícono fijado del Explorador que ahora es el del reemplazo.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CambioDeIcono {
    /// Nuestro acceso directo, en la carpeta de los fijados.
    puesto: String,
    original: Entrada,
}

/// Una pieza cambiada, con lo necesario para deshacerlo.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Activo {
    pub programa: Option<Programa>,
    pub funciones: BTreeSet<String>,
    pub apagada: bool,
    /// Cómo estaba lo del usuario.
    pub respaldo: Respaldo,
    /// Cómo estaban los servicios que apagamos.
    pub servicios: Vec<Antes>,
    /// Cómo estaban las tareas programadas que apagamos.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tareas: Vec<TareaAntes>,
    /// Cómo estaba la configuración del equipo que cambiamos.
    pub ajustes: Vec<AjusteAntes>,
    /// El ícono de la barra de tareas que cambiamos.
    #[serde(default)]
    pub icono: Option<CambioDeIcono>,
    /// Si el reemplazo quedó abierto por nosotros y hay que cerrarlo al sacarlo.
    #[serde(default)]
    pub abierto: bool,
    /// El programa que Windows abre en lugar del .exe original.
    #[serde(default)]
    pub ifeo: Option<IfeoAntes>,
    /// Bytes que usaba la pieza antes de apagarla.
    pub memoria_antes: usize,
    /// Cuándo se cambió la configuración del equipo, en segundos desde 1970: vale por completo
    /// después de reiniciar.
    pub ajustado: u64,
}

impl Activo {
    fn vacio(&self) -> bool {
        self.funciones.is_empty()
            && !self.apagada
            && self.servicios.is_empty()
            && self.tareas.is_empty()
            && self.ajustes.is_empty()
            && self.icono.is_none()
            && self.ifeo.is_none()
    }

    pub fn opciones(&self) -> Opciones {
        Opciones { funciones: self.funciones.clone(), apagada: self.apagada }
    }

    pub fn falta_reiniciar(&self) -> bool {
        let prendido = Duration::from_millis(unsafe { GetTickCount64() }).as_secs();
        !self.ajustes.is_empty() && self.ajustado > ahora().saturating_sub(prendido)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Estado {
    /// Por id de pieza.
    pub activos: BTreeMap<String, Activo>,
    /// Apps de inicio que apagamos, con lo necesario para volver a encenderlas.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub arranque: BTreeMap<String, Respaldo>,
}

/// Lo que se quiere que quede puesto en una pieza.
#[derive(Default)]
struct Destino {
    id: String,
    programa: Option<Programa>,
    funciones: BTreeSet<String>,
    escrituras: Vec<Escritura>,
    apagada: bool,
    servicios: Vec<String>,
    tareas: Vec<String>,
    ajustes: Vec<Ajuste>,
    procesos: Vec<String>,
    ventanas: Vec<String>,
    icono: bool,
    abrir: bool,
    /// El .exe original y el `Debugger` que lo reemplaza.
    ifeo: Option<(String, String)>,
}

/// Aplica cada cambio en la configuración de Windows y termina: nada nuestro queda abierto.
pub struct Gestor {
    registro: Registro,
    sistema: Box<dyn Control>,
    carpeta: PathBuf,
    /// Los accesos directos fijados en la barra de tareas.
    fijados: PathBuf,
    /// La carpeta de Inicio del menú Start del usuario.
    inicio: PathBuf,
}

impl Gestor {
    pub fn nuevo(
        registro: Registro,
        sistema: Box<dyn Control>,
        carpeta: PathBuf,
        fijados: PathBuf,
    ) -> Self {
        Self { registro, sistema, carpeta, fijados, inicio: PathBuf::new() }
    }

    /// La carpeta de accesos directos que arrancan solos al iniciar sesión.
    pub fn con_inicio(mut self, ruta: PathBuf) -> Self {
        self.inicio = ruta;
        self
    }

    pub fn del_usuario() -> io::Result<Self> {
        let variable = |nombre: &str| {
            std::env::var_os(nombre)
                .map(PathBuf::from)
                .ok_or_else(|| io::Error::other(format!("The {nombre} variable is missing.")))
        };
        let sistema = Box::new(ConPermiso { programa: std::env::current_exe()? });
        let datos = variable("LOCALAPPDATA")?;
        let (anterior, carpeta) = (datos.join("Piezas"), datos.join("Brickslap"));
        // Abierta, seguiría escribiendo en la carpeta vieja.
        if !carpeta.exists()
            && anterior.is_dir()
            && procesos::listar()?.iter().any(|p| p.es("piezas.exe"))
        {
            return Err(io::Error::other("Close Piezas first, then open Brickslap again."));
        }
        traspaso::traer(&anterior, &carpeta)?;
        let appdata = variable("APPDATA")?;
        let fijados = appdata.join(barra::CARPETA);
        let inicio = appdata.join(r"Microsoft\Windows\Start Menu\Programs\Startup");
        Ok(Self::nuevo(Registro::usuario(), sistema, carpeta, fijados).con_inicio(inicio))
    }

    fn carpeta_piezas(&self) -> PathBuf {
        self.carpeta.join("parts")
    }

    fn carpeta_conectores(&self) -> PathBuf {
        self.carpeta.join("connectors")
    }

    /// Abrir este archivo devuelve todo a Windows sin este programa.
    pub fn archivo_restaurar(&self) -> PathBuf {
        self.carpeta.join("restore.reg")
    }

    fn archivo_estado(&self) -> PathBuf {
        self.carpeta.join("state.json")
    }

    pub fn catalogo(&self) -> Catalogo {
        Catalogo::cargar(&self.carpeta_piezas(), &self.carpeta_conectores())
    }

    /// Suma un servicio de Windows como pieza y devuelve su id.
    pub fn agregar_servicio(&self, servicio: &Servicio) -> io::Result<String> {
        let ya =
            self.catalogo().piezas.into_iter().find(|pieza| {
                pieza.servicios.iter().any(|s| s.eq_ignore_ascii_case(&servicio.nombre))
            });
        match ya {
            Some(pieza) => Ok(pieza.id),
            None => pieza::agregar(&self.carpeta_piezas(), &servicio.nombre, &servicio.visible),
        }
    }

    /// Suma un programa cualquiera como reemplazo de `pieza` y devuelve su id.
    pub fn agregar_programa(&self, pieza: &Pieza, programa: &Path) -> io::Result<String> {
        let existentes = self.catalogo().conectores;
        conector::agregar(&self.carpeta_conectores(), &existentes, pieza, programa)
    }
    /// Suma un .exe de Windows para poder reemplazarlo por otro programa. Devuelve el id de la
    /// pieza; si ya había una para ese .exe, devuelve la suya.
    pub fn agregar_aplicacion(&self, original: &Path) -> io::Result<String> {
        let archivo = original
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| io::Error::other("Choose a Windows program (.exe)."))?
            .to_owned();
        if !original.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe"))
            || !conector::existe(original)
        {
            return Err(io::Error::other("Choose a Windows program (.exe)."));
        }
        if let Some(pieza) = self
            .catalogo()
            .piezas
            .iter()
            .find(|p| p.ejecutable.as_deref().is_some_and(|e| e.eq_ignore_ascii_case(&archivo)))
        {
            return Ok(pieza.id.clone());
        }
        if procesos::protegido(&archivo) {
            return Err(io::Error::other("Windows needs this program; it can't be replaced here."));
        }
        let stem = original.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let limpio: String = stem
            .to_lowercase()
            .chars()
            .map(|c| if c.is_alphanumeric() { c } else { '-' })
            .collect();
        let base = format!("programa-{limpio}");
        let existentes = self.catalogo().piezas;
        let carpeta = self.carpeta_piezas();
        let id = (1..)
            .map(|n| if n == 1 { base.clone() } else { format!("{base}-{n}") })
            .find(|id| {
                !existentes.iter().any(|p| p.id == *id)
                    && !carpeta.join(format!("{id}.toml")).exists()
            })
            .expect("siempre hay un número libre");
        let pieza = Pieza {
            id: id.clone(),
            nombre: stem,
            original: archivo.clone(),
            descripcion: format!("Replace {archivo} with another program."),
            nota: "Windows asks for administrator permission once. If the replacement is missing, the original opens. Only works for programs Windows starts by this .exe.".into(),
            confirmar: String::new(),
            servicios: Vec::new(),
            tareas: Vec::new(),
            ajustes: Vec::new(),
            procesos: Vec::new(),
            mide: vec![archivo.clone()],
            ventanas: Vec::new(),
            prescindible: false,
            funciones: vec![Funcion {
                id: "reemplazar".into(),
                nombre: "Use instead".into(),
                detalle: format!("Opens instead of {archivo}, from every shortcut."),
                accion: Accion::Ejecutable,
                ajustes: Vec::new(),
            }],
            ejecutable: Some(archivo),
            archivo: None,
        };
        fs::create_dir_all(&carpeta)?;
        let texto = toml::to_string(&pieza).map_err(io::Error::other)?;
        fs::write(carpeta.join(format!("{id}.toml")), texto)?;
        Ok(id)
    }

    pub fn estado(&self) -> io::Result<Estado> {
        match fs::read(self.archivo_estado()) {
            Ok(datos) => serde_json::from_slice(&datos).map_err(io::Error::other),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Estado::default()),
            Err(error) => Err(error),
        }
    }

    /// Deja cada pieza como se pide. Todo lo que necesita administrador va en un solo permiso.
    pub fn aplicar(&self, pedidos: &[Pedido]) -> io::Result<()> {
        let destinos = pedidos.iter().map(|p| self.destino(p)).collect::<io::Result<_>>()?;
        self.llevar_a(destinos, false).map(drop)
    }

    /// Los servicios que hay que apagar para apagar `nombres`, en orden: antes de cada uno van los
    /// que dependen de él.
    pub fn planear_apagado(&self, nombres: &[String]) -> io::Result<Vec<String>> {
        let mut plan: Vec<String> = Vec::new();
        for nombre in nombres {
            for otro in self.sistema.dependientes(nombre)?.iter().chain([nombre]) {
                if !plan.contains(otro) {
                    plan.push(otro.clone());
                }
            }
        }
        Ok(plan)
    }

    /// Apaga estos servicios, en este orden y con un solo permiso. Los que Windows no deja apagar
    /// quedan como estaban; devuelve sus nombres.
    pub fn apagar_servicios(&self, servicios: &[Servicio]) -> io::Result<Vec<String>> {
        let ids: Vec<_> =
            servicios.iter().map(|s| self.agregar_servicio(s)).collect::<io::Result<_>>()?;
        let catalogo = self.catalogo();
        let estado = self.estado()?;
        let mut destinos: Vec<Destino> = Vec::new();
        for id in ids {
            if destinos.iter().any(|d| d.id == id) {
                continue;
            }
            let pieza = catalogo.pieza(&id).expect("recién agregada").clone();
            let activo = estado.activos.get(&id);
            let programa = activo.and_then(|a| a.programa.as_ref());
            let conector = programa.and_then(|p| catalogo.conector(&p.conector)).cloned();
            let opciones = activo.map(Activo::opciones).unwrap_or_default();
            let opciones = Opciones { apagada: true, ..opciones };
            destinos.push(self.destino(&Pedido { pieza, conector, opciones })?);
        }
        self.llevar_a(destinos, true)
    }

    /// Devuelve estas piezas a como estaban.
    pub fn restaurar(&self, piezas: &[String]) -> io::Result<()> {
        let activos = self.estado()?.activos;
        let puestas = piezas.iter().filter(|id| activos.contains_key(*id));
        let destinos = puestas.map(|id| Destino { id: id.clone(), ..Destino::default() });
        self.llevar_a(destinos.collect(), false).map(drop)
    }
    /// Devuelve todo a Windows: las piezas y las apps de inicio que se apagaron.
    pub fn restaurar_todo(&self) -> io::Result<()> {
        let mut estado = self.estado()?;
        if !estado.arranque.is_empty() {
            for (_, respaldo) in std::mem::take(&mut estado.arranque) {
                respaldo.revertir(&self.registro)?;
            }
            if estado.activos.is_empty() {
                self.cerrar(estado)?;
            } else {
                self.guardar(&estado)?;
            }
        }
        let ids: Vec<String> = self.estado()?.activos.keys().cloned().collect();
        if !ids.is_empty() {
            self.restaurar(&ids)?;
        }
        Ok(())
    }

    /// Las apps que arrancan al iniciar sesión en esta cuenta.
    pub fn arranque(&self) -> io::Result<Vec<Arranque>> {
        let mut lista = Vec::new();
        for (nombre, valor) in self.registro.valores(INICIO)? {
            if nombre.to_lowercase().starts_with("brickslap ") {
                continue;
            }
            let Some(comando) = registro::texto_sz(&valor) else {
                continue;
            };
            let activo = match self.registro.leer(APROBADO_RUN, &nombre)? {
                Some(valor) => aprobado_activo(&valor),
                None => true,
            };
            lista.push(Arranque { clave: format!("run:{nombre}"), nombre, comando, activo });
        }
        if let Ok(archivos) = fs::read_dir(&self.inicio) {
            for archivo in archivos.flatten() {
                let ruta = archivo.path();
                let extension = ruta.extension().and_then(|e| e.to_str()).map(str::to_lowercase);
                if !matches!(extension.as_deref(), Some("lnk" | "url" | "exe")) || !ruta.is_file() {
                    continue;
                }
                let nombre = archivo.file_name().to_string_lossy().into_owned();
                let activo = match self.registro.leer(APROBADO_CARPETA, &nombre)? {
                    Some(valor) => aprobado_activo(&valor),
                    None => true,
                };
                lista.push(Arranque {
                    clave: format!("carpeta:{nombre}"),
                    nombre,
                    comando: ruta.display().to_string(),
                    activo,
                });
            }
        }
        lista.sort_by_key(|a| a.nombre.to_lowercase());
        Ok(lista)
    }

    /// Apaga o vuelve a encender una app de inicio. Solo toca esta cuenta.
    pub fn cambiar_arranque(&self, clave: &str, activo: bool) -> io::Result<()> {
        let (origen, _) =
            clave.split_once(':').ok_or_else(|| io::Error::other("Unknown startup app."))?;
        let aprobado = match origen {
            "run" => APROBADO_RUN,
            "carpeta" => APROBADO_CARPETA,
            _ => return Err(io::Error::other("Unknown startup app.")),
        };
        let app = self
            .arranque()?
            .into_iter()
            .find(|a| a.clave == clave)
            .ok_or_else(|| io::Error::other("That startup app is no longer there."))?;
        let mut estado = self.estado()?;
        if activo {
            if let Some(respaldo) = estado.arranque.remove(clave) {
                respaldo.revertir(&self.registro)?;
            } else if !app.activo {
                let valor = Valor { tipo: REG_BINARY, datos: ARRANQUE_ENCENDIDO.to_vec() };
                self.registro.escribir(aprobado, &app.nombre, &valor)?;
            }
            self.cerrar(estado)?;
            return Ok(());
        }
        if !app.activo {
            return Ok(());
        }
        let plan = vec![Escritura {
            clave: aprobado.to_owned(),
            nombre: app.nombre.clone(),
            valor: Valor { tipo: REG_BINARY, datos: ARRANQUE_APAGADO.to_vec() },
        }];
        let respaldo = Respaldo::tomar(&self.registro, plan)?;
        respaldo.aplicar(&self.registro)?;
        estado.arranque.insert(clave.to_owned(), respaldo);
        self.guardar(&estado)
    }

    /// Lo que `aplicar` cambiaría, sin tocar nada.
    pub fn vista_previa(&self, pedidos: &[Pedido]) -> io::Result<VistaPrevia> {
        let mut previa = VistaPrevia::default();
        let estado = self.estado()?;
        for pedido in pedidos {
            let destino = self.destino(pedido)?;
            let activo = estado.activos.get(&pedido.pieza.id).cloned().unwrap_or_default();
            self.prever(&destino, &activo, &mut previa)?;
        }
        Ok(previa)
    }

    /// Lo que `restaurar` cambiaría para estas piezas.
    pub fn vista_previa_restaurar(&self, piezas: &[String]) -> io::Result<VistaPrevia> {
        let estado = self.estado()?;
        let mut previa = VistaPrevia::default();
        for id in piezas {
            if let Some(activo) = estado.activos.get(id) {
                let destino = Destino { id: id.clone(), ..Destino::default() };
                self.prever(&destino, activo, &mut previa)?;
            }
        }
        Ok(previa)
    }

    /// Lo que `restaurar_todo` cambiaría.
    pub fn vista_previa_todo(&self) -> io::Result<VistaPrevia> {
        let estado = self.estado()?;
        let mut previa = VistaPrevia::default();
        for (id, activo) in &estado.activos {
            let destino = Destino { id: id.clone(), ..Destino::default() };
            self.prever(&destino, activo, &mut previa)?;
        }
        for (clave, respaldo) in &estado.arranque {
            if let Some(cambio) = respaldo.cambios.first()
                && self.registro.leer(&cambio.clave, &cambio.nombre)?.as_ref()
                    == Some(&cambio.despues)
            {
                let nombre = clave.split_once(':').map_or(clave.as_str(), |(_, n)| n);
                empujar(&mut previa, format!("Startup   {nombre} starts again"));
            }
        }
        Ok(previa)
    }

    fn prever(
        &self,
        destino: &Destino,
        activo: &Activo,
        previa: &mut VistaPrevia,
    ) -> io::Result<()> {
        // Todo lo que se escribe en la configuración del usuario: lo que se devuelve de antes y
        // lo nuevo, solo con el valor final.
        let mut finales: Vec<(String, String, Option<Valor>)> = Vec::new();
        for cambio in &activo.respaldo.cambios {
            finales.push((cambio.clave.clone(), cambio.nombre.clone(), cambio.antes.clone()));
        }
        for escritura in &destino.escrituras {
            match finales
                .iter_mut()
                .find(|(c, n, _)| *c == escritura.clave && *n == escritura.nombre)
            {
                Some(f) => f.2 = Some(escritura.valor.clone()),
                None => finales.push((
                    escritura.clave.clone(),
                    escritura.nombre.clone(),
                    Some(escritura.valor.clone()),
                )),
            }
        }
        for (clave, nombre, final_) in finales {
            if self.registro.leer(&clave, &nombre)? == final_ {
                continue;
            }
            let ruta = match nombre.is_empty() {
                true => format!("HKCU\\{clave}"),
                false => format!("HKCU\\{clave}\\{nombre}"),
            };
            let texto = match final_ {
                Some(valor) => format!("{ruta} = {}", describir_valor(&valor)),
                None => format!("{ruta} (remove)"),
            };
            empujar(previa, format!("Registry  {texto}"));
        }
        for antes in activo.servicios.iter().filter(|s| !destino.servicios.contains(&s.nombre)) {
            if self.sistema.consultar(&antes.nombre)?.is_some_and(|ahora| ahora.apagado()) {
                empujar(
                    previa,
                    format!(
                        "Service   {} starts again ({})",
                        antes.nombre,
                        inicio_texto(antes.inicio)
                    ),
                );
                previa.pide_permiso = true;
            }
        }
        for nombre in &destino.servicios {
            if self.sistema.consultar(nombre)?.is_some_and(|ahora| !ahora.apagado()) {
                empujar(previa, format!("Service   {nombre} stops and stays disabled"));
                previa.pide_permiso = true;
            }
        }
        for tarea in activo.tareas.iter().filter(|t| !destino.tareas.contains(&t.nombre)) {
            if self.sistema.consultar_tarea(&tarea.nombre)? == Some(false) {
                empujar(previa, format!("Task      {} starts again", tarea.nombre));
                previa.pide_permiso = true;
            }
        }
        for nombre in &destino.tareas {
            if self.sistema.consultar_tarea(nombre)? == Some(true) {
                empujar(previa, format!("Task      {nombre} is disabled"));
                previa.pide_permiso = true;
            }
        }
        for AjusteAntes { ajuste, antes, .. } in
            activo.ajustes.iter().filter(|a| !destino.ajustes.contains(&a.ajuste))
        {
            if self.sistema.consultar_ajuste(ajuste)? != Some(ajuste.valor) {
                continue;
            }
            let valor = antes.map_or("(remove)".to_owned(), |v| v.to_string());
            empujar(
                previa,
                format!("Policy    HKLM\\{}\\{} = {valor}", ajuste.clave, ajuste.nombre),
            );
            previa.pide_permiso = true;
        }
        for ajuste in &destino.ajustes {
            if self.sistema.consultar_ajuste(ajuste)? != Some(ajuste.valor) {
                empujar(
                    previa,
                    format!(
                        "Policy    HKLM\\{}\\{} = {}",
                        ajuste.clave, ajuste.nombre, ajuste.valor
                    ),
                );
                previa.pide_permiso = true;
            }
        }
        if let Some(ifeo) = &activo.ifeo {
            let sigue =
                destino.ifeo.as_ref().is_some_and(|(exe, _)| exe.eq_ignore_ascii_case(&ifeo.exe));
            if !sigue && self.sistema.consultar_ifeo(&ifeo.exe)?.as_deref() == Some(&ifeo.despues) {
                let valor = match &ifeo.antes {
                    Some(antes) => format!("= {antes}"),
                    None => " (remove)".to_owned(),
                };
                empujar(
                    previa,
                    format!("Program   HKLM\\{}\\Debugger{valor}", sistema::clave_ifeo(&ifeo.exe)),
                );
                previa.pide_permiso = true;
            }
        }
        if let Some((exe, valor)) = &destino.ifeo {
            let actual = self.sistema.consultar_ifeo(exe)?;
            let nuestro = activo
                .ifeo
                .as_ref()
                .filter(|i| i.exe.eq_ignore_ascii_case(exe))
                .map(|i| i.despues.as_str());
            if actual.as_deref() != Some(valor.as_str()) {
                if actual.is_some() && actual.as_deref() != nuestro {
                    empujar(previa, format!("Conflict  another program already replaces {exe}"));
                } else {
                    let nombre =
                        destino.programa.as_ref().map_or("the replacement", |p| p.nombre.as_str());
                    empujar(previa, format!("Program   {exe} opens with {nombre}"));
                    empujar(
                        previa,
                        format!("Registry  HKLM\\{}\\Debugger = {valor}", sistema::clave_ifeo(exe)),
                    );
                    if let Ok(trigger) = sistema::ruta_trigger() {
                        empujar(previa, format!("File      {}", trigger.display()));
                    }
                    previa.pide_permiso = true;
                }
            } else if !self.sistema.trigger_presente() {
                if let Ok(trigger) = sistema::ruta_trigger() {
                    empujar(previa, format!("File      {}", trigger.display()));
                }
                previa.pide_permiso = true;
            }
        }
        if destino.icono
            && activo.icono.is_none()
            && let Some(programa) = &destino.programa
        {
            empujar(previa, format!("Taskbar   the pinned icon becomes {}", programa.nombre));
        }
        if activo.icono.is_some() && !destino.icono {
            empujar(previa, "Taskbar   the File Explorer icon comes back".to_owned());
        }
        if !destino.abrir
            && activo.abierto
            && let Some(programa) = &activo.programa
        {
            empujar(previa, format!("App       {} closes", programa.nombre));
        }
        Ok(())
    }

    fn destino(&self, Pedido { pieza, conector, opciones }: &Pedido) -> io::Result<Destino> {
        let programa = conector.as_ref().map(encontrar).transpose()?;
        let apagada = opciones.apagada && pieza.se_apaga();
        let mut destino = Destino { id: pieza.id.clone(), apagada, ..Destino::default() };
        if apagada {
            destino.servicios = pieza.servicios.clone();
            destino.tareas = pieza.tareas.clone();
            for ajuste in &pieza.ajustes {
                aplicar_ajuste(&mut destino, ajuste);
            }
            destino.procesos = pieza.procesos.clone();
        }
        for funcion in pieza.funciones.iter().filter(|f| opciones.funciones.contains(&f.id)) {
            let (Some(programa), Some(conector)) = (&programa, conector) else {
                return Err(io::Error::other("Choose a program first."));
            };
            destino.funciones.insert(funcion.id.clone());
            for ajuste in &funcion.ajustes {
                aplicar_ajuste(&mut destino, ajuste);
            }
            destino.icono |= funcion.accion == Accion::Icono;
            destino.abrir |= funcion.accion == Accion::Barra;
            destino.escrituras.extend(match funcion.accion {
                Accion::Carpetas => self.abrir_carpetas(pieza, conector, &programa.ruta)?,
                Accion::Icono => abrir_inicio(ICONO, programa),
                Accion::WinE => abrir_inicio(WIN_E, programa),
                Accion::Escritorio => vec![usar_de_escritorio(programa)?],
                Accion::Barra => vec![abrir_con_windows(&pieza.id, programa)],
                Accion::Ejecutable => {
                    let exe =
                        pieza.ejecutable.clone().filter(|e| sistema::exe_valido(e)).ok_or_else(
                            || io::Error::other("This part can't replace that program."),
                        )?;
                    if programa
                        .ruta
                        .file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.eq_ignore_ascii_case(&exe))
                    {
                        return Err(io::Error::other("That program is the original Windows part."));
                    }
                    let trigger = sistema::ruta_trigger()?;
                    let valor = sistema::valor_ifeo(&trigger, &programa.ruta);
                    destino.ifeo = Some((exe, valor));
                    Vec::new()
                }
            });
        }
        if !destino.funciones.is_empty() {
            destino.ventanas = pieza.ventanas.clone();
        }
        if let Some(programa) = programa.as_ref().filter(|p| p.residente && apagada) {
            destino.escrituras.push(abrir_con_windows(&pieza.id, programa));
        }
        destino.programa = programa;
        Ok(destino)
    }

    /// Siempre parte de lo original, así el respaldo nunca guarda un cambio nuestro como si
    /// fuera de Windows. El respaldo va al disco antes que cada cambio: un corte se deshace.
    /// Con `seguir`, lo que Windows no deje apagar no frena al resto: devuelve esos servicios.
    fn llevar_a(&self, destinos: Vec<Destino>, seguir: bool) -> io::Result<Vec<String>> {
        let mut negados = Vec::new();
        if destinos.is_empty() {
            return Ok(negados);
        }
        let mut estado = self.estado()?;
        let previo = estado.clone();
        let mut ordenes = Vec::new();
        let mut salientes = Vec::new();
        for destino in &destinos {
            let antes = estado.activos.remove(&destino.id).unwrap_or_default();
            let sigue = destino.abrir && destino.programa == antes.programa;
            salientes.push(antes.programa.clone().filter(|_| antes.abierto && !sigue));
            antes.respaldo.revertir(&self.registro)?;
            let mut activo = Activo {
                programa: destino.programa.clone(),
                funciones: destino.funciones.clone(),
                apagada: destino.apagada,
                abierto: destino.abrir,
                respaldo: Respaldo::default(),
                memoria_antes: match (destino.apagada, antes.apagada) {
                    (true, false) => self.memoria(&destino.servicios, &destino.procesos)?,
                    _ => antes.memoria_antes,
                },
                ..antes
            };
            self.comparar(destino, &mut activo, &mut ordenes)?;
            estado.activos.insert(destino.id.clone(), activo);
        }

        // Primero lo que pide permiso: si lo niegan, no cambió nada. Mientras tanto el disco
        // guarda lo necesario para deshacer tanto lo de antes como lo nuevo.
        if !ordenes.is_empty() {
            self.guardar(&unir(&previo, &estado))?;
            if let Err(error) = self.sistema.ordenar(&ordenes, seguir) {
                for destino in &destinos {
                    if let Some(activo) = previo.activos.get(&destino.id) {
                        activo.respaldo.aplicar(&self.registro)?;
                    }
                }
                self.cerrar(previo)?;
                avisar_cambio();
                return Err(error);
            }
        }

        let mut resultado = Ok(());
        for (destino, saliente) in destinos.into_iter().zip(salientes) {
            let activo = estado.activos.get_mut(&destino.id).expect("recién puesta");
            activo.respaldo = Respaldo::tomar(&self.registro, destino.escrituras)?;
            // Lo que ya no se usa del equipo se devolvió recién; no hace falta recordarlo.
            activo.servicios.retain(|s| destino.servicios.contains(&s.nombre));
            activo.tareas.retain(|t| destino.tareas.contains(&t.nombre));
            activo.ajustes.retain(|a| destino.ajustes.contains(&a.ajuste));
            if seguir {
                let encendido = |nombre: &str| {
                    io::Result::Ok(self.sistema.consultar(nombre)?.is_some_and(|s| !s.apagado()))
                };
                for antes in std::mem::take(&mut activo.servicios) {
                    match encendido(&antes.nombre)? {
                        true => negados.push(antes.nombre),
                        false => activo.servicios.push(antes),
                    }
                }
                // Si no quedó nada apagado, la pieza sigue siendo la de Windows.
                activo.apagada = !activo.servicios.is_empty()
                    || !activo.ajustes.is_empty()
                    || !destino.servicios.iter().any(|nombre| negados.contains(nombre));
            }
            self.guardar(&estado)?;
            let activo = estado.activos.get_mut(&destino.id).expect("recién puesta");
            if let Err(error) = activo.respaldo.aplicar(&self.registro) {
                activo.respaldo.revertir(&self.registro)?;
                activo.respaldo = Respaldo::default();
                activo.funciones.clear();
                activo.abierto = false;
                resultado = Err(error);
                continue;
            }
            self.cambiar_icono(&mut estado, &destino.id, destino.icono)?;
            let activo = estado.activos.get_mut(&destino.id).expect("recién puesta");
            self.sistema.cerrar(&destino.procesos, &destino.ventanas)?;
            if let Some(programa) = saliente {
                self.sistema.despedir(&programa)?;
            }
            // Para no esperar al próximo inicio de sesión.
            if let Some(programa) = &activo.programa
                && (activo.abierto || programa.residente && activo.apagada)
            {
                self.sistema.abrir(programa)?;
            }
        }
        self.cerrar(estado)?;
        avisar_cambio();
        resultado.map(|()| negados)
    }

    /// Pone el reemplazo en la barra de tareas en el lugar del Explorador, o devuelve el original.
    /// Si el usuario no tiene fijado el Explorador no hay nada que cambiar.
    fn cambiar_icono(&self, estado: &mut Estado, id: &str, reemplazar: bool) -> io::Result<()> {
        let activo = estado.activos.get_mut(id).expect("la pieza está puesta");
        if let Some(CambioDeIcono { puesto, original }) = activo.icono.take() {
            self.cambiar_entrada(&puesto, &original)?;
            match fs::remove_file(self.fijados.join(puesto)) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => {}
            }
        }
        let Some(programa) = activo.programa.as_ref().filter(|_| reemplazar) else {
            return Ok(());
        };
        let Some(original) = self.entrada_fijada(barra::ARCHIVO)? else {
            return Ok(());
        };
        let libre = |nombre: &String| !self.fijados.join(nombre).exists();
        let puesto =
            [format!("{}.lnk", programa.nombre), format!("{} (Brickslap).lnk", programa.nombre)]
                .into_iter()
                .find(libre)
                .ok_or_else(|| io::Error::other("Another pinned icon already has that name."))?;
        let archivo = self.fijados.join(&puesto);
        barra::acceso(programa, &archivo)?;
        let nueva = Entrada::nueva(&archivo, &barra::id(programa))?;
        activo.icono = Some(CambioDeIcono { puesto, original });
        self.guardar(estado)?;
        self.cambiar_entrada(barra::ARCHIVO, &nueva)
    }

    fn lista_de_la_barra(&self) -> io::Result<Option<[Vec<u8>; 2]>> {
        let leer = |valor| self.registro.leer(barra::LISTA, valor);
        Ok(match (leer("Favorites")?, leer("FavoritesResolve")?) {
            (Some(lista), Some(resueltos)) => Some([lista.datos, resueltos.datos]),
            _ => None,
        })
    }

    fn entrada_fijada(&self, archivo: &str) -> io::Result<Option<Entrada>> {
        Ok(self.lista_de_la_barra()?.and_then(|[lista, resueltos]| {
            Some(barra::reemplazar(&lista, &resueltos, archivo, &Entrada::default())?.1)
        }))
    }

    /// Si `archivo` ya no está fijado, el usuario lo sacó y se respeta.
    fn cambiar_entrada(&self, archivo: &str, nueva: &Entrada) -> io::Result<()> {
        let Some([lista, resueltos]) = self.lista_de_la_barra()? else {
            return Ok(());
        };
        let Some(([lista, resueltos], _)) = barra::reemplazar(&lista, &resueltos, archivo, nueva)
        else {
            return Ok(());
        };
        let escribir = |nombre, tipo, datos| {
            self.registro.escribir(barra::LISTA, nombre, &Valor { tipo, datos })
        };
        escribir("Favorites", REG_BINARY, lista)?;
        escribir("FavoritesResolve", REG_BINARY, resueltos)?;
        // Con este contador la barra sabe que tiene que volver a leer la lista.
        let cambios = self.registro.leer(barra::LISTA, "FavoritesChanges")?;
        let cambios = cambios.and_then(|v| v.datos.try_into().ok()).map_or(0, u32::from_le_bytes);
        escribir("FavoritesChanges", REG_DWORD, cambios.wrapping_add(1).to_le_bytes().to_vec())?;
        self.sistema.refrescar_barra();
        Ok(())
    }

    /// Suma a `ordenes` lo que falta para llegar a `destino`, y a `activo` cómo estaba antes.
    fn comparar(
        &self,
        destino: &Destino,
        activo: &mut Activo,
        ordenes: &mut Vec<Orden>,
    ) -> io::Result<()> {
        let cuantas = ordenes.len();
        for antes in activo.servicios.iter().filter(|s| !destino.servicios.contains(&s.nombre)) {
            ordenes.push(Orden::Restaurar(antes.clone()));
        }
        for antes in activo.ajustes.iter().filter(|a| !destino.ajustes.contains(&a.ajuste)) {
            ordenes.push(Orden::Devolver(antes.clone()));
        }
        for nombre in &destino.servicios {
            // Si Windows lo volvió a encender se apaga de nuevo, sin perder cómo estaba al principio.
            let Some(ahora) = self.sistema.consultar(nombre)?.filter(|s| !s.apagado()) else {
                continue;
            };
            ordenes.push(Orden::Apagar(nombre.clone()));
            if !activo.servicios.iter().any(|s| s.nombre == *nombre) {
                activo.servicios.push(ahora);
            }
        }
        for antes in activo.tareas.iter().filter(|t| !destino.tareas.contains(&t.nombre)) {
            ordenes.push(Orden::DevolverTarea(antes.clone()));
        }
        for nombre in &destino.tareas {
            if self.sistema.consultar_tarea(nombre)? != Some(true) {
                continue;
            }
            ordenes.push(Orden::Tarea { nombre: nombre.clone(), antes: true, despues: false });
            if !activo.tareas.iter().any(|t| t.nombre == *nombre) {
                activo.tareas.push(TareaAntes {
                    nombre: nombre.clone(),
                    antes: true,
                    despues: false,
                });
            }
        }
        for ajuste in &destino.ajustes {
            let antes = self.sistema.consultar_ajuste(ajuste)?;
            if antes == Some(ajuste.valor) {
                continue;
            }
            ordenes.push(Orden::Ajustar(ajuste.clone()));
            if !activo.ajustes.iter().any(|a| a.ajuste == *ajuste) {
                activo.ajustes.push(AjusteAntes { ajuste: ajuste.clone(), antes });
            }
        }
        if ordenes[cuantas..].iter().any(|o| matches!(o, Orden::Ajustar(_))) {
            activo.ajustado = ahora();
        }
        self.comparar_ifeo(destino, activo, ordenes)
    }

    /// Cambia o devuelve el `Debugger` de IFEO de la pieza. No pisa el de otro programa.
    fn comparar_ifeo(
        &self,
        destino: &Destino,
        activo: &mut Activo,
        ordenes: &mut Vec<Orden>,
    ) -> io::Result<()> {
        let anterior = activo.ifeo.clone();
        let nuevo = destino.ifeo.as_ref();
        let mismo = match (&anterior, nuevo) {
            (Some(previo), Some((exe, _))) => previo.exe.eq_ignore_ascii_case(exe),
            _ => false,
        };
        if let Some(previo) = &anterior
            && !mismo
        {
            let actual = self.sistema.consultar_ifeo(&previo.exe)?;
            if actual.as_deref() == Some(previo.despues.as_str()) {
                ordenes.push(Orden::DevolverIfeo(previo.clone()));
            }
            activo.ifeo = None;
        }
        let Some((exe, valor)) = nuevo else {
            return Ok(());
        };
        let actual = self.sistema.consultar_ifeo(exe)?;
        let previo = activo.ifeo.clone().filter(|p| p.exe.eq_ignore_ascii_case(exe));
        match previo {
            Some(previo) if previo.despues == *valor => {
                if actual.as_deref() != Some(valor.as_str()) {
                    if actual.is_some() {
                        return Err(io::Error::other(format!(
                            "Another program already replaces {exe}."
                        )));
                    }
                    ordenes.push(Orden::Ifeo {
                        exe: exe.clone(),
                        antes: None,
                        despues: valor.clone(),
                    });
                    activo.ifeo = Some(IfeoAntes {
                        exe: exe.clone(),
                        antes: previo.antes,
                        despues: valor.clone(),
                    });
                } else if !self.sistema.trigger_presente() {
                    ordenes.push(Orden::Ifeo {
                        exe: exe.clone(),
                        antes: actual.clone(),
                        despues: valor.clone(),
                    });
                }
            }
            Some(previo) => {
                if actual.as_deref() != Some(previo.despues.as_str()) && actual.is_some() {
                    return Err(io::Error::other(format!(
                        "Another program changed how {exe} opens."
                    )));
                }
                ordenes.push(Orden::Ifeo {
                    exe: exe.clone(),
                    antes: actual,
                    despues: valor.clone(),
                });
                activo.ifeo = Some(IfeoAntes {
                    exe: exe.clone(),
                    antes: previo.antes,
                    despues: valor.clone(),
                });
            }
            None => {
                if actual.is_some() {
                    return Err(io::Error::other(format!(
                        "Another program already replaces {exe}."
                    )));
                }
                ordenes.push(Orden::Ifeo { exe: exe.clone(), antes: None, despues: valor.clone() });
                activo.ifeo =
                    Some(IfeoAntes { exe: exe.clone(), antes: None, despues: valor.clone() });
            }
        }
        Ok(())
    }

    /// Guarda el estado sin las piezas que ya no tienen nada puesto.
    fn cerrar(&self, mut estado: Estado) -> io::Result<()> {
        estado.activos.retain(|_, activo| !activo.vacio());
        if !estado.activos.is_empty() || !estado.arranque.is_empty() {
            return self.guardar(&estado);
        }
        for archivo in [self.archivo_estado(), self.archivo_restaurar()] {
            match fs::remove_file(archivo) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => {}
            }
        }
        Ok(())
    }

    fn guardar(&self, estado: &Estado) -> io::Result<()> {
        let activos = || estado.activos.values();
        let reg = registro::archivo_reg(
            activos().map(|a| &a.respaldo).chain(estado.arranque.values()),
            &[VERBO, VERBO_ANTERIOR, EXPLORAR, ICONO, WIN_E],
            activos().flat_map(|a| &a.servicios),
            activos().flat_map(|a| &a.ajustes),
            activos().filter_map(|a| a.ifeo.as_ref()),
        );
        fs::create_dir_all(&self.carpeta)?;
        escribir_entero(&self.archivo_restaurar(), &reg)?;
        let datos = serde_json::to_vec_pretty(estado).map_err(io::Error::other)?;
        escribir_entero(&self.archivo_estado(), &datos)
    }

    /// Qué anda mal con una pieza cambiada, si algo anda mal.
    pub fn problema(&self, activo: &Activo) -> io::Result<Option<String>> {
        if let Some(programa) = &activo.programa
            && !conector::existe(&programa.ruta)
        {
            return Ok(Some(format!("{} is no longer installed.", programa.nombre)));
        }
        for antes in &activo.servicios {
            if self.sistema.consultar(&antes.nombre)?.is_some_and(|ahora| !ahora.apagado()) {
                return Ok(Some(format!("Windows turned {} back on.", antes.nombre)));
            }
        }
        for tarea in &activo.tareas {
            if self.sistema.consultar_tarea(&tarea.nombre)? == Some(true) {
                return Ok(Some(format!(
                    "Windows turned the {} task back on.",
                    tarea.nombre.rsplit('\\').next().unwrap_or(&tarea.nombre)
                )));
            }
        }
        if activo.abierto && self.sistema.barra_visible()? {
            let nombre = activo.programa.as_ref().map_or("the taskbar app", |p| p.nombre.as_str());
            return Ok(Some(format!(
                "The Windows taskbar is still showing. Open {nombre} and turn on its option to \
                 replace the taskbar, or press Repair to open it."
            )));
        }
        for AjusteAntes { ajuste, .. } in &activo.ajustes {
            if self.sistema.consultar_ajuste(ajuste)? != Some(ajuste.valor) {
                return Ok(Some(format!("Windows changed the {} setting.", ajuste.nombre)));
            }
        }
        if let Some(ifeo) = &activo.ifeo {
            match self.sistema.consultar_ifeo(&ifeo.exe) {
                Ok(actual) if actual.as_deref() == Some(ifeo.despues.as_str()) => {
                    if !self.sistema.trigger_presente() {
                        return Ok(Some(
                            "Brickslap's trigger file is missing. Press Repair to put it back."
                                .into(),
                        ));
                    }
                    if let Some(programa) = &activo.programa
                        && let Ok(trigger) = sistema::ruta_trigger()
                        && ifeo.despues != sistema::valor_ifeo(&trigger, &programa.ruta)
                    {
                        return Ok(Some(
                            "Brickslap's launcher is out of date. Press Repair to update it."
                                .into(),
                        ));
                    }
                }
                Ok(_) => {
                    return Ok(Some(format!("Another program changed how {} opens.", ifeo.exe)));
                }
                Err(error) => return Ok(Some(error.to_string())),
            }
        }
        if activo.respaldo.alterados(&self.registro)? > 0 {
            return Ok(Some("Another program changed some of these settings.".into()));
        }
        Ok(None)
    }

    fn memoria(&self, servicios: &[String], nombres: &[String]) -> io::Result<usize> {
        Ok(memoria(&procesos::listar()?, &sistema::listar()?, servicios, nombres))
    }

    fn abrir_carpetas(
        &self,
        pieza: &Pieza,
        conector: &Conector,
        programa: &Path,
    ) -> io::Result<Vec<Escritura>> {
        let comando = comando(programa, &conector.abrir_carpeta, "%V");
        let mut plan = vec![
            escritura(VERBO, "", &format!("Open with {}", conector.nombre)),
            escritura(&format!(r"{VERBO}\command"), "", &comando),
        ];
        // Otras apps piden «explore» en vez de abrir; si alguien ya lo tomó, es suyo. Lo que
        // pusimos nosotros todavía figura, porque el plan se arma antes de deshacerlo.
        let nuestro = self.estado()?.activos.get(&pieza.id).is_some_and(|activo| {
            activo.respaldo.claves_creadas.iter().any(|clave| clave == EXPLORAR)
        });
        if nuestro || !self.registro.existe(EXPLORAR)? {
            plan.push(escritura(EXPLORAR, "ProgrammaticAccessOnly", ""));
            plan.push(escritura(&format!(r"{EXPLORAR}\command"), "", &comando));
        }
        // Al final: el verbo ya existe cuando pasa a ser el predeterminado.
        plan.push(escritura(CARPETAS, "", "Brickslap"));
        Ok(plan)
    }
}

fn aplicar_ajuste(destino: &mut Destino, ajuste: &Ajuste) {
    if ajuste.usuario {
        destino.escrituras.push(Escritura {
            clave: ajuste.clave.clone(),
            nombre: ajuste.nombre.clone(),
            valor: Valor { tipo: REG_DWORD, datos: ajuste.valor.to_le_bytes().to_vec() },
        });
    } else {
        destino.ajustes.push(ajuste.clone());
    }
}

fn aprobado_activo(valor: &Valor) -> bool {
    valor.datos.first().is_none_or(|byte| matches!(byte, 0 | 2))
}

fn inicio_texto(inicio: u32) -> &'static str {
    match inicio {
        2 => "automatic",
        3 => "on demand",
        4 => "disabled",
        _ => "as before",
    }
}

fn describir_valor(valor: &Valor) -> String {
    if let Some(texto) = registro::texto_sz(valor) {
        return format!("{texto:?}");
    }
    if valor.tipo == REG_DWORD
        && let Ok(datos) = <[u8; 4]>::try_from(valor.datos.as_slice())
    {
        return u32::from_le_bytes(datos).to_string();
    }
    format!("{} ({} bytes)", hex(&valor.datos), valor.datos.len())
}

fn hex(datos: &[u8]) -> String {
    datos.iter().map(|b| format!("{b:02x}")).collect()
}

fn empujar(previa: &mut VistaPrevia, linea: String) {
    if !previa.cambios.contains(&linea) {
        previa.cambios.push(linea);
    }
}

fn encontrar(conector: &Conector) -> io::Result<Programa> {
    let ruta = conector
        .detectar()
        .ok_or_else(|| io::Error::other(format!("{} isn't installed.", conector.nombre)))?;
    let mut procesos = conector.procesos.clone();
    if procesos.is_empty() {
        procesos.push(ruta.file_name().unwrap_or_default().to_string_lossy().into_owned());
    }
    Ok(Programa {
        conector: conector.id.clone(),
        nombre: conector.nombre.clone(),
        ruta,
        argumentos: conector.abrir_inicio.clone(),
        aumid: conector.aumid.clone(),
        procesos,
        cerrar: conector.cerrar.clone(),
        residente: conector.residente,
    })
}

/// Windows lo abre cada vez que se inicia sesión.
fn abrir_con_windows(pieza: &str, programa: &Programa) -> Escritura {
    let abrir = comando(&programa.ruta, &programa.argumentos, "");
    escritura(INICIO, &format!("Brickslap {pieza}"), &abrir)
}

fn abrir_inicio(verbo: &str, programa: &Programa) -> Vec<Escritura> {
    let clave = format!(r"{verbo}\command");
    vec![
        escritura(&clave, "", &comando(&programa.ruta, &programa.argumentos, "")),
        escritura(&clave, "DelegateExecute", ""),
    ]
}

/// Windows abre esto al iniciar sesión, en lugar de explorer.exe. Si el programa ya no está, la
/// misma orden devuelve explorer.exe: no depende de que Brickslap siga instalada.
fn usar_de_escritorio(programa: &Programa) -> io::Result<Escritura> {
    let ruta = programa.ruta.display().to_string();
    let abrir = comando(&programa.ruta, &programa.argumentos, "");
    // Windows separa este valor por comas, y cmd le da otro sentido a los demás.
    if abrir.contains([',', '%', '^', '!']) {
        return Err(io::Error::other("The path of a desktop app can't contain , % ^ or !"));
    }
    let orden = format!(
        "cmd.exe /d /c if exist \"{ruta}\" (start \"\" {abrir}) else (reg.exe delete \
         \"HKCU\\{SESION}\" /v Shell /f & start \"\" explorer.exe)"
    );
    Ok(escritura(SESION, "Shell", &orden))
}

fn escritura(clave: &str, nombre: &str, texto: &str) -> Escritura {
    Escritura { clave: clave.into(), nombre: nombre.into(), valor: Valor::texto(texto) }
}

fn comando(programa: &Path, argumentos: &[String], ruta: &str) -> String {
    let argumentos = entre_comillas(argumentos, ruta);
    format!("\"{}\" {argumentos}", programa.display()).trim_end().to_owned()
}

/// Lo de `antes` más lo que `nuevo` cambia del equipo.
fn unir(antes: &Estado, nuevo: &Estado) -> Estado {
    let mut unido = antes.clone();
    for (id, activo) in &nuevo.activos {
        let destino = unido.activos.entry(id.clone()).or_default();
        for servicio in &activo.servicios {
            if !destino.servicios.contains(servicio) {
                destino.servicios.push(servicio.clone());
            }
        }
        for ajuste in &activo.ajustes {
            if !destino.ajustes.contains(ajuste) {
                destino.ajustes.push(ajuste.clone());
            }
        }
    }
    unido
}

fn ahora() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

/// Memoria privada de los procesos `nombres` y de los que alojan solo a `servicios`. Un proceso
/// compartido con otros servicios no cuenta: apagar uno no lo cierra.
pub fn memoria(
    procesos: &[Proceso],
    todos: &[Servicio],
    servicios: &[String],
    nombres: &[String],
) -> usize {
    let propio = |s: &Servicio| servicios.iter().any(|n| n.eq_ignore_ascii_case(&s.nombre));
    procesos
        .iter()
        .filter(|proceso| {
            nombres.iter().any(|n| proceso.es(n))
                || (proceso.pid != 0
                    && todos.iter().any(|s| s.pid == proceso.pid)
                    && todos.iter().filter(|s| s.pid == proceso.pid).all(propio))
        })
        .map(|proceso| proceso.privada)
        .sum()
}

fn escribir_entero(ruta: &Path, datos: &[u8]) -> io::Result<()> {
    let temporal = ruta.with_extension("tmp");
    fs::write(&temporal, datos)?;
    fs::rename(temporal, ruta)
}

fn avisar_cambio() {
    unsafe {
        SHChangeNotify(SHCNE_ASSOCCHANGED as i32, SHCNF_IDLIST, std::ptr::null(), std::ptr::null())
    };
}
