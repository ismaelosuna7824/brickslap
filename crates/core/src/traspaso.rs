//! Brickslap se llamaba Piezas. Esto trae lo que guardó con ese nombre, para que lo que ya se
//! cambió en Windows se pueda seguir deshaciendo.

use std::path::Path;
use std::{fs, io};

const NOMBRES: &[(&str, &str)] = &[
    ("estado.json", "state.json"),
    ("restaurar.reg", "restore.reg"),
    ("piezas", "parts"),
    ("conectores", "connectors"),
];

/// Pasa `antes` a `ahora`. La carpeta se mueve al final: un corte a la mitad se retoma.
pub(crate) fn traer(antes: &Path, ahora: &Path) -> io::Result<()> {
    if ahora.exists() || !antes.is_dir() {
        return Ok(());
    }
    for (viejo, nuevo) in NOMBRES {
        match fs::rename(antes.join(viejo), antes.join(nuevo)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    match fs::read_dir(antes.join("parts")) {
        Ok(archivos) => {
            for archivo in archivos {
                traducir(&archivo?.path())?;
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    fs::rename(antes, ahora)
}

/// La descripción de un servicio agregado desde la lista la escribía Piezas, en español.
fn traducir(archivo: &Path) -> io::Result<()> {
    let texto = fs::read_to_string(archivo)?;
    let Some((inicio, resto)) = texto.split_once("Servicio de Windows «") else {
        return Ok(());
    };
    let resto = resto.replacen('»', "”", 1);
    fs::write(archivo, format!("{inicio}Windows service “{resto}"))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn trae_todo_una_sola_vez() {
        let base = std::env::temp_dir().join(format!("BrickslapTraspaso-{}", std::process::id()));
        let (antes, ahora) = (base.join("Piezas"), base.join("Brickslap"));
        fs::create_dir_all(antes.join("piezas")).unwrap();
        fs::write(antes.join("estado.json"), "original").unwrap();
        let pieza = "nombre = \"Cola\"\ndescripcion = \"Servicio de Windows «Spooler».\"\n";
        fs::write(antes.join("piezas/servicio-spooler.toml"), pieza).unwrap();

        traer(&antes, &ahora).unwrap();
        assert!(!antes.exists());
        assert_eq!(fs::read_to_string(ahora.join("state.json")).unwrap(), "original");
        assert_eq!(
            fs::read_to_string(ahora.join("parts/servicio-spooler.toml")).unwrap(),
            "nombre = \"Cola\"\ndescripcion = \"Windows service “Spooler”.\"\n"
        );

        // Si después vuelven a abrir Piezas, lo suyo no pisa lo nuevo.
        fs::create_dir_all(&antes).unwrap();
        fs::write(antes.join("estado.json"), "tardío").unwrap();
        traer(&antes, &ahora).unwrap();
        assert_eq!(fs::read_to_string(ahora.join("state.json")).unwrap(), "original");
        fs::remove_dir_all(&base).unwrap();
    }
}
