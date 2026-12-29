//! Un conector dice cómo se abre un programa que puede ocupar el lugar de una pieza.

use crate::pieza::Pieza;
use serde::{Deserialize, Serialize};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::{fs, io};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

pub(crate) const INCLUIDOS: &[&str] = &[
    include_str!("../connectors/files.toml"),
    include_str!("../connectors/everything.toml"),
    include_str!("../connectors/smooth.toml"),
    include_str!("../connectors/argus.toml"),
    include_str!("../connectors/procexp.toml"),
    include_str!("../connectors/cairo.toml"),
    include_str!("../connectors/explorerpp.toml"),
];
const RUTA: &str = "{ruta}";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Conector {
    pub id: String,
    /// Id de la pieza que reemplaza.
    pub pieza: String,
    pub nombre: String,
    #[serde(default)]
    pub descripcion: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sitio: Option<String>,
    /// Id en winget, para ofrecer instalarlo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub winget: Option<String>,
    /// Dónde puede estar el programa; vale el primero que exista. Acepta `%VARIABLES%`.
    pub programa: Vec<String>,
    /// Su id de aplicación, si es una app empaquetada.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aumid: Option<String>,
    /// Sus procesos, si no se llaman como el programa: el principal primero.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub procesos: Vec<String>,
    /// Argumentos para abrir una carpeta; `{ruta}` es la carpeta.
    #[serde(default)]
    pub abrir_carpeta: Vec<String>,
    /// Argumentos para abrirlo sin carpeta: con Win + E o al iniciar sesión.
    #[serde(default)]
    pub abrir_inicio: Vec<String>,
    /// Argumentos para pedirle que se cierre. Sin ellos se terminan sus procesos.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cerrar: Vec<String>,
    /// Si tiene que estar siempre abierto; Windows lo abre al iniciar sesión.
    #[serde(default)]
    pub residente: bool,
    /// El archivo del usuario que lo define; los incluidos no tienen.
    #[serde(skip)]
    pub archivo: Option<PathBuf>,
}

impl Conector {
    pub(crate) fn leer(texto: &str) -> Result<Self, String> {
        let conector: Self = toml::from_str(texto).map_err(|e| e.message().to_owned())?;
        if conector.id.is_empty() || conector.nombre.trim().is_empty() {
            return Err("id or nombre is missing".into());
        }
        let Self { abrir_carpeta, abrir_inicio, cerrar, .. } = &conector;
        if abrir_carpeta.iter().chain(abrir_inicio).chain(cerrar).any(|a| a.contains('"')) {
            return Err("arguments can't contain quotes: they are added automatically".into());
        }
        Ok(conector)
    }

    pub(crate) fn sabe_abrir_carpetas(&self) -> bool {
        self.abrir_carpeta.iter().any(|a| a.contains(RUTA))
    }

    /// Lo instala con winget y espera a que termine.
    pub fn instalar(&self) -> io::Result<()> {
        let id = self.winget.as_deref().expect("solo se ofrece instalar con un id de winget");
        let salida = Command::new("winget")
            .args(["install", "--exact", "--id", id, "--source", "winget"])
            .args(["--accept-package-agreements", "--accept-source-agreements"])
            .arg("--disable-interactivity")
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .output()
            .map_err(|error| match error.kind() {
                io::ErrorKind::NotFound => io::Error::other("winget isn't available on this PC."),
                _ => error,
            })?;
        // Manda lo que hay en el equipo: winget también falla si ya estaba instalado.
        if self.detectar().is_some() {
            return Ok(());
        }
        let texto = String::from_utf8_lossy(&salida.stdout);
        let motivo = texto.lines().rev().map(str::trim).find(|l| !l.is_empty());
        Err(io::Error::other(motivo.unwrap_or("winget didn't say why.").to_owned()))
    }

    /// El programa instalado, si está.
    pub fn detectar(&self) -> Option<PathBuf> {
        self.programa.iter().map(|p| PathBuf::from(expandir(p))).find(|p| existe(p))
    }
}

/// Los alias de las apps empaquetadas no se pueden abrir como archivos, así que se mira la
/// entrada y no su destino.
pub fn existe(programa: &Path) -> bool {
    programa.is_absolute() && fs::symlink_metadata(programa).is_ok_and(|m| !m.is_dir())
}

fn expandir(texto: &str) -> String {
    let mut salida = String::with_capacity(texto.len());
    let mut resto = texto;
    while let Some((antes, desde)) = resto.split_once('%') {
        salida.push_str(antes);
        match desde.split_once('%').and_then(|(n, r)| Some((std::env::var(n).ok()?, r))) {
            Some((valor, despues)) => {
                salida.push_str(&valor);
                resto = despues;
            }
            None => {
                salida.push('%');
                resto = desde;
            }
        }
    }
    salida + resto
}

/// `"argumento" "argumento"…`, con `ruta` en el lugar de `{ruta}`.
pub(crate) fn entre_comillas(argumentos: &[String], ruta: &str) -> String {
    let partes: Vec<_> =
        argumentos.iter().map(|a| format!("\"{}\"", a.replace(RUTA, ruta))).collect();
    partes.join(" ")
}

/// Crea en `carpeta` el conector de un programa elegido a mano y devuelve su id.
pub(crate) fn agregar(
    carpeta: &Path,
    existentes: &[Conector],
    pieza: &Pieza,
    programa: &Path,
) -> io::Result<String> {
    let nombre = programa.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let es_exe = programa.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe"));
    if !es_exe || !existe(programa) {
        return Err(io::Error::other("Choose a program (.exe)."));
    }
    let archivo = format!("{nombre}.exe");
    if archivo.eq_ignore_ascii_case("explorer.exe")
        || pieza.procesos.iter().any(|p| p.eq_ignore_ascii_case(&archivo))
        || pieza.ejecutable.as_deref().is_some_and(|e| e.eq_ignore_ascii_case(&archivo))
    {
        return Err(io::Error::other("That program is the original Windows part."));
    }
    let ruta = programa.display().to_string();
    if let Some(igual) =
        existentes.iter().find(|c| c.pieza == pieza.id && c.programa == [ruta.clone()])
    {
        return Ok(igual.id.clone());
    }
    let base: String =
        nombre.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).collect();
    let base = format!("{}-{base}", pieza.id);
    let id = (1..)
        .map(|n| if n == 1 { base.clone() } else { format!("{base}-{n}") })
        .find(|id| {
            !existentes.iter().any(|c| c.id == *id) && !carpeta.join(format!("{id}.toml")).exists()
        })
        .expect("siempre hay un número libre");
    // Un programa conocido se abre y se cierra igual aunque esté en otra carpeta.
    let conocido = existentes.iter().find(|c| {
        let suyo =
            |p: &String| p.rsplit('\\').next().is_some_and(|n| n.eq_ignore_ascii_case(&archivo));
        c.pieza == pieza.id && c.archivo.is_none() && c.programa.iter().any(suyo)
    });
    let conector = Conector {
        id: id.clone(),
        pieza: pieza.id.clone(),
        nombre,
        descripcion: String::new(),
        sitio: None,
        winget: None,
        programa: vec![ruta],
        aumid: None,
        procesos: Vec::new(),
        abrir_carpeta: vec![RUTA.into()],
        abrir_inicio: conocido.map(|c| c.abrir_inicio.clone()).unwrap_or_default(),
        cerrar: conocido.map(|c| c.cerrar.clone()).unwrap_or_default(),
        // Sin funciones que lo abran, la única forma de usarlo es que esté abierto.
        residente: pieza.funciones.is_empty(),
        archivo: None,
    };
    fs::create_dir_all(carpeta)?;
    let texto = toml::to_string(&conector).map_err(io::Error::other)?;
    fs::write(carpeta.join(format!("{id}.toml")), texto)?;
    Ok(id)
}
