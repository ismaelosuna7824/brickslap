//! Busca la última versión en GitHub Releases y la pone en el lugar de este ejecutable.
//!
//! Windows no deja borrar un programa abierto, pero sí cambiarle el nombre: el actual pasa a
//! `.old`, el nuevo toma su lugar y el próximo arranque borra el viejo.

use brickslap_core::registro::{Registro, Valor};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::path::Path;
use std::process::Command;
use std::time::Duration;
use std::{env, fs, io};
use ureq::Agent;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const ULTIMA: &str = "https://api.github.com/repos/ismaelosuna7824/brickslap/releases/latest";
const ARCHIVO: &str = "brickslap.exe";
const TOPE: u64 = 200 * 1024 * 1024;
/// Donde el instalador anota la versión que muestra Windows; el id está en `installer.iss`.
const INSTALADA: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{7C1D9E52-3B0A-4C5E-9A44-6E1F0B8D2A71}_is1";

#[derive(Clone)]
pub struct Nueva {
    pub version: Version,
    direccion: String,
    sha256: String,
}

#[derive(Deserialize)]
struct Publicacion {
    tag_name: String,
    assets: Vec<Archivo>,
}

#[derive(Deserialize)]
struct Archivo {
    name: String,
    browser_download_url: String,
    /// `sha256:…`; lo calcula GitHub al subirlo.
    digest: Option<String>,
}

fn agente(limite: Duration) -> Agent {
    let tls = TlsConfig::builder()
        .provider(TlsProvider::NativeTls)
        .root_certs(RootCerts::PlatformVerifier)
        .build();
    Agent::config_builder()
        .https_only(true)
        .tls_config(tls)
        .user_agent(concat!("brickslap/", env!("CARGO_PKG_VERSION")))
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_global(Some(limite))
        .build()
        .into()
}

/// La última versión publicada, si es más nueva que esta.
pub fn buscar() -> io::Result<Option<Nueva>> {
    let texto = match agente(Duration::from_secs(30)).get(ULTIMA).call() {
        Ok(mut respuesta) => respuesta.body_mut().read_to_string(),
        // Todavía no hay ninguna publicada.
        Err(ureq::Error::StatusCode(404)) => return Ok(None),
        Err(error) => Err(error),
    }
    .map_err(|e| io::Error::other(format!("Couldn't check for updates: {e}")))?;
    let publicacion: Publicacion = serde_json::from_str(&texto).map_err(io::Error::other)?;
    let version = Version::parse(publicacion.tag_name.trim_start_matches('v'))
        .map_err(|e| io::Error::other(format!("Release {}: {e}", publicacion.tag_name)))?;
    if version <= Version::parse(VERSION).expect("la versión de Cargo es válida") {
        return Ok(None);
    }
    let falta = || io::Error::other(format!("Release {version} has no {ARCHIVO} to download."));
    let archivo = publicacion.assets.into_iter().find(|a| a.name == ARCHIVO).ok_or_else(falta)?;
    let sha256 = archivo.digest.as_deref().and_then(|d| d.strip_prefix("sha256:"));
    let sha256 = sha256.ok_or_else(falta)?.to_owned();
    Ok(Some(Nueva { version, direccion: archivo.browser_download_url, sha256 }))
}

/// La descarga, la comprueba y la deja en el lugar de este ejecutable. Vale al volver a abrirlo.
pub fn instalar(nueva: &Nueva) -> io::Result<()> {
    let datos = agente(Duration::from_secs(15 * 60))
        .get(&nueva.direccion)
        .call()
        .and_then(|mut r| r.body_mut().with_config().limit(TOPE).read_to_vec())
        .map_err(|e| io::Error::other(format!("Couldn't download the update: {e}")))?;
    cambiar(&env::current_exe()?, &datos, &nueva.sha256)?;
    // Si se abrió sin instalar, no hay nada que anotar.
    let registro = Registro::usuario();
    if registro.existe(INSTALADA)? {
        let version = Valor::texto(&nueva.version.to_string());
        registro.escribir(INSTALADA, "DisplayVersion", &version)?;
    }
    Ok(())
}

fn cambiar(ejecutable: &Path, datos: &[u8], sha256: &str) -> io::Result<()> {
    let suma: String = Sha256::digest(datos).iter().map(|b| format!("{b:02x}")).collect();
    if !suma.eq_ignore_ascii_case(sha256) {
        return Err(io::Error::other("The download was damaged. Nothing changed; try again."));
    }
    let (nuevo, viejo) = (ejecutable.with_extension("new"), ejecutable.with_extension("old"));
    fs::write(&nuevo, datos)?;
    fs::rename(ejecutable, &viejo)?;
    fs::rename(&nuevo, ejecutable).inspect_err(|_| {
        let _ = fs::rename(&viejo, ejecutable);
    })
}

/// Abre la versión recién puesta. Quien llama cierra esta.
pub fn reabrir() -> io::Result<()> {
    // Windows sigue informando la ruta con la que se abrió, aunque el archivo cambió de nombre.
    Command::new(env::current_exe()?).spawn().map(drop)
}

/// Borra lo que dejó la última actualización. Si el anterior no terminó de cerrarse, queda para
/// la próxima vez.
pub fn limpiar() {
    if let Ok(ejecutable) = env::current_exe() {
        let _ = fs::remove_file(ejecutable.with_extension("old"));
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn una_descarga_mala_no_toca_el_programa() {
        let carpeta = env::temp_dir().join(format!("BrickslapUpdate-{}", std::process::id()));
        fs::create_dir_all(&carpeta).unwrap();
        let ejecutable = carpeta.join("brickslap.exe");
        fs::write(&ejecutable, "viejo").unwrap();
        // SHA-256 de «nuevo».
        let suma = Sha256::digest("nuevo").iter().map(|b| format!("{b:02x}")).collect::<String>();

        assert!(cambiar(&ejecutable, b"cortado", &suma).is_err());
        assert_eq!(fs::read_to_string(&ejecutable).unwrap(), "viejo");
        assert_eq!(fs::read_dir(&carpeta).unwrap().count(), 1);

        cambiar(&ejecutable, b"nuevo", &suma).unwrap();
        assert_eq!(fs::read_to_string(&ejecutable).unwrap(), "nuevo");
        fs::remove_dir_all(&carpeta).unwrap();
    }
}
