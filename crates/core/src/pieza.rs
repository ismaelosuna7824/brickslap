//! Una pieza es una parte de Windows que se puede apagar y cambiar por otra cosa.

use crate::Opciones;
use crate::procesos;
use crate::sistema::{self, Ajuste};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::{fs, io};

pub(crate) const INCLUIDAS: &[&str] = &[
    include_str!("../parts/explorador.toml"),
    include_str!("../parts/anuncios.toml"),
    include_str!("../parts/entrega.toml"),
    include_str!("../parts/explorador-opciones.toml"),
    include_str!("../parts/taskmgr.toml"),
    include_str!("../parts/barra.toml"),
    include_str!("../parts/escritorio.toml"),
    include_str!("../parts/busqueda.toml"),
    include_str!("../parts/widgets.toml"),
    include_str!("../parts/telemetria.toml"),
    include_str!("../parts/edge.toml"),
    include_str!("../parts/ia.toml"),
    include_str!("../parts/juegos.toml"),
    include_str!("../parts/mapas.toml"),
];

const SUELTO: &str = "servicio-";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pieza {
    pub id: String,
    pub nombre: String,
    /// Cómo se llama lo que trae Windows.
    pub original: String,
    #[serde(default)]
    pub descripcion: String,
    /// Qué deja de andar o sigue abierto; se muestra antes de apagarla.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub nota: String,
    /// Lo que hay que saber antes de pasarle una función al reemplazo; si está, se pregunta.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub confirmar: String,
    /// Servicios que se detienen al apagarla.
    #[serde(default)]
    pub servicios: Vec<String>,
    /// Tareas programadas que se desactivan al apagarla.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tareas: Vec<String>,
    /// Políticas que le dicen a Windows que no la use más.
    #[serde(default, rename = "ajuste")]
    pub ajustes: Vec<Ajuste>,
    /// Procesos que se cierran al apagarla; que no vuelvan depende de los servicios y ajustes.
    #[serde(default)]
    pub procesos: Vec<String>,
    /// Otros procesos suyos, que no se cierran pero cuentan en la memoria que usa.
    #[serde(default)]
    pub mide: Vec<String>,
    /// Clases de las ventanas que se cierran cuando el reemplazo toma su lugar.
    #[serde(default)]
    pub ventanas: Vec<String>,
    /// Si casi nadie la extraña: va en la limpieza.
    #[serde(default)]
    pub prescindible: bool,
    /// Lo que puede pasar a hacer el reemplazo.
    #[serde(default, rename = "funcion")]
    pub funciones: Vec<Funcion>,
    /// El .exe de Windows que se reemplaza, si la pieza cambia uno por otro.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ejecutable: Option<String>,
    /// El archivo del usuario que la define; las incluidas no tienen.
    #[serde(skip)]
    pub archivo: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Funcion {
    pub id: String,
    pub nombre: String,
    #[serde(default)]
    pub detalle: String,
    pub accion: Accion,
    /// Lo que hay que cambiar en el equipo para que Windows la respete.
    #[serde(default, rename = "ajuste")]
    pub ajustes: Vec<Ajuste>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Accion {
    /// El ícono del Explorador, en la barra de tareas y en Inicio.
    Icono,
    /// Abrir carpetas del disco.
    Carpetas,
    /// El atajo Win + E.
    WinE,
    /// Solo la barra de tareas: el reemplazo queda abierto junto al escritorio de Windows.
    Barra,
    /// Cualquier programa que Windows abra por su .exe, como el Administrador de tareas.
    Ejecutable,
    /// Escritorio, barra de tareas e Inicio: lo que Windows abre al iniciar sesión.
    Escritorio,
}

impl Pieza {
    pub(crate) fn leer(texto: &str) -> Result<Self, String> {
        let pieza: Self = toml::from_str(texto).map_err(|e| e.message().to_owned())?;
        if pieza.id.is_empty() || pieza.nombre.trim().is_empty() {
            return Err("id or nombre is missing".into());
        }
        if let Some(nombre) = pieza.procesos.iter().find(|p| procesos::protegido(p)) {
            return Err(format!("Windows needs the {nombre} process"));
        }
        if let Some(tarea) = pieza.tareas.iter().find(|t| !sistema::tarea_valida(t)) {
            return Err(format!("{tarea} isn't a valid scheduled task"));
        }
        let ajustes = pieza.funciones.iter().flat_map(|f| &f.ajustes).chain(&pieza.ajustes);
        if let Some(ajuste) = ajustes.into_iter().find(|a| !a.permitido()) {
            return Err(format!("Brickslap can't change {}", ajuste.clave));
        }
        if pieza.funciones.iter().any(|f| f.accion == Accion::Ejecutable)
            && !pieza.ejecutable.as_deref().is_some_and(sistema::exe_valido)
        {
            return Err("ejecutable must be a .exe name Windows can start".into());
        }
        if pieza.funciones.is_empty() && !pieza.se_apaga() {
            return Err("it has no servicios, procesos or funciones".into());
        }
        Ok(pieza)
    }

    /// Si tiene algo que apagar.
    pub fn se_apaga(&self) -> bool {
        !self.servicios.is_empty()
            || !self.tareas.is_empty()
            || !self.ajustes.is_empty()
            || !self.procesos.is_empty()
    }

    /// Si es un servicio elegido de la lista, y no una pieza pensada como tal.
    pub fn es_servicio_suelto(&self) -> bool {
        self.id.starts_with(SUELTO)
    }

    /// Todo lo que se puede pasar al reemplazo o apagar.
    pub fn completa(&self) -> Opciones {
        Opciones {
            funciones: self.funciones.iter().map(|f| f.id.clone()).collect(),
            apagada: self.se_apaga(),
        }
    }

    /// Si apagarla o cambiarla necesita administrador.
    pub fn pide_permiso(&self) -> bool {
        !self.servicios.is_empty()
            || !self.tareas.is_empty()
            || self.ajustes.iter().any(|a| !a.usuario)
            || self
                .funciones
                .iter()
                .any(|f| f.accion == Accion::Ejecutable || f.ajustes.iter().any(|a| !a.usuario))
    }
}

/// Crea en `carpeta` la pieza de un servicio elegido de la lista y devuelve su id.
pub(crate) fn agregar(carpeta: &Path, nombre: &str, visible: &str) -> io::Result<String> {
    let id = format!("{SUELTO}{}", nombre.to_lowercase());
    let pieza = Pieza {
        id: id.clone(),
        nombre: visible.to_owned(),
        original: visible.to_owned(),
        descripcion: format!("Windows service “{nombre}”."),
        nota: String::new(),
        confirmar: String::new(),
        servicios: vec![nombre.to_owned()],
        tareas: Vec::new(),
        ajustes: Vec::new(),
        procesos: Vec::new(),
        mide: Vec::new(),
        ventanas: Vec::new(),
        prescindible: false,
        funciones: Vec::new(),
        ejecutable: None,
        archivo: None,
    };
    fs::create_dir_all(carpeta)?;
    let texto = toml::to_string(&pieza).map_err(io::Error::other)?;
    fs::write(carpeta.join(format!("{id}.toml")), texto)?;
    Ok(id)
}
