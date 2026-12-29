//! Las piezas y los programas conocidos: los incluidos más los archivos del usuario.

use crate::conector::{self, Conector};
use crate::pieza::{self, Accion, Pieza};
use std::fs;
use std::path::{Path, PathBuf};

pub struct Catalogo {
    pub piezas: Vec<Pieza>,
    pub conectores: Vec<Conector>,
    /// Archivos que no se pudieron usar, con el motivo.
    pub errores: Vec<String>,
}

impl Catalogo {
    pub(crate) fn cargar(piezas: &Path, conectores: &Path) -> Self {
        let mut catalogo = Self {
            piezas: pieza::INCLUIDAS
                .iter()
                .map(|t| Pieza::leer(t).expect("pieza incluida válida"))
                .collect(),
            conectores: conector::INCLUIDOS
                .iter()
                .map(|t| Conector::leer(t).expect("conector incluido válido"))
                .collect(),
            errores: Vec::new(),
        };
        for (archivo, texto) in archivos(piezas) {
            let leida =
                texto.and_then(|t| Pieza::leer(&t)).and_then(|p| match catalogo.pieza(&p.id) {
                    Some(_) => Err(format!("the id “{}” is already in use", p.id)),
                    None => Ok(Pieza { archivo: Some(archivo.clone()), ..p }),
                });
            match leida {
                Ok(pieza) => catalogo.piezas.push(pieza),
                Err(error) => catalogo.fallo(&archivo, &error),
            }
        }
        for (archivo, texto) in archivos(conectores) {
            let leido = texto.and_then(|t| Conector::leer(&t)).and_then(|c| {
                catalogo.revisar(&c)?;
                Ok(Conector { archivo: Some(archivo.clone()), ..c })
            });
            match leido {
                Ok(conector) => catalogo.conectores.push(conector),
                Err(error) => catalogo.fallo(&archivo, &error),
            }
        }
        catalogo
    }

    pub fn pieza(&self, id: &str) -> Option<&Pieza> {
        self.piezas.iter().find(|p| p.id == id)
    }

    pub fn conector(&self, id: &str) -> Option<&Conector> {
        self.conectores.iter().find(|c| c.id == id)
    }

    fn revisar(&self, conector: &Conector) -> Result<(), String> {
        if self.conector(&conector.id).is_some() {
            return Err(format!("the id “{}” is already in use", conector.id));
        }
        let pieza = self
            .pieza(&conector.pieza)
            .ok_or_else(|| format!("there is no part called “{}”", conector.pieza))?;
        let abre_carpetas = pieza.funciones.iter().any(|f| f.accion == Accion::Carpetas);
        if abre_carpetas && !conector.sabe_abrir_carpetas() {
            return Err("abrir_carpeta needs {ruta}".into());
        }
        if pieza.funciones.is_empty() && !conector.residente {
            return Err("this part has no funciones, so the program must be residente".into());
        }
        Ok(())
    }

    fn fallo(&mut self, archivo: &Path, error: &str) {
        let nombre = archivo.file_name().unwrap_or_default().to_string_lossy();
        self.errores.push(format!("{nombre}: {error}"));
    }
}

fn archivos(carpeta: &Path) -> Vec<(PathBuf, Result<String, String>)> {
    let mut rutas: Vec<PathBuf> = fs::read_dir(carpeta)
        .into_iter()
        .flatten()
        .filter_map(|entrada| Some(entrada.ok()?.path()))
        .filter(|ruta| ruta.extension().is_some_and(|e| e == "toml"))
        .collect();
    rutas.sort();
    rutas
        .into_iter()
        .map(|ruta| {
            let texto = fs::read_to_string(&ruta).map_err(|e| e.to_string());
            (ruta, texto)
        })
        .collect()
}
