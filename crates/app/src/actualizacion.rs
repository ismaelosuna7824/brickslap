//! Busca la última versión en GitHub Releases y la pone en el lugar de este ejecutable.
//!
//! Windows no deja borrar un programa abierto, pero sí cambiarle el nombre: el actual pasa a
//! `.old`, el nuevo toma su lugar y el próximo arranque borra el viejo.

use brickslap_core::registro::{Registro, Valor};
use ed25519_dalek::{Signature, VerifyingKey};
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
const SUMAS: &str = "SHA256SUMS.txt";
const FIRMA: &str = "SHA256SUMS.sig";
const TOPE: u64 = 200 * 1024 * 1024;
/// Clave pública Ed25519 de las publicaciones; el par está en el secreto RELEASE_SIGNING_KEY.
const CLAVE_PUBLICA: &str = "4c75093dd0cb034904a3364870dfb12a6025816d83981419403683b5ed605037";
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
    let exe = asset(&publicacion, ARCHIVO)?;
    let direccion = exe.browser_download_url.clone();
    let suma_url = asset(&publicacion, SUMAS)?.browser_download_url.clone();
    let firma_url = asset(&publicacion, FIRMA)?.browser_download_url.clone();
    let cliente = agente(Duration::from_secs(30));
    let sumas = descargar(&cliente, &suma_url, 64 * 1024)?;
    let firma = descargar(&cliente, &firma_url, 1024)?;
    let firma = std::str::from_utf8(&firma)
        .map_err(|_| io::Error::other("The release signature isn't text."))?
        .trim();
    verificar_firma(&sumas, firma)?;
    let sha256 = hash_de(&sumas, ARCHIVO)?;
    Ok(Some(Nueva { version, direccion, sha256 }))
}

fn asset<'a>(publicacion: &'a Publicacion, nombre: &str) -> io::Result<&'a Archivo> {
    publicacion.assets.iter().find(|a| a.name == nombre).ok_or_else(|| {
        io::Error::other(format!(
            "Release {} has no {nombre}; it can't be verified.",
            publicacion.tag_name
        ))
    })
}

fn descargar(cliente: &Agent, direccion: &str, tope: u64) -> io::Result<Vec<u8>> {
    cliente
        .get(direccion)
        .call()
        .and_then(|mut r| r.body_mut().with_config().limit(tope).read_to_vec())
        .map_err(|e| io::Error::other(format!("Couldn't download the release manifest: {e}")))
}

fn de_hex(texto: &str) -> io::Result<Vec<u8>> {
    if !texto.len().is_multiple_of(2) {
        return Err(io::Error::other("Bad hex value in the release manifest."));
    }
    (0..texto.len() / 2)
        .map(|i| {
            let byte = texto
                .get(i * 2..i * 2 + 2)
                .ok_or_else(|| io::Error::other("Bad hex value in the release manifest."))?;
            u8::from_str_radix(byte, 16).map_err(|e| {
                io::Error::other(format!("Bad hex value in the release manifest: {e}"))
            })
        })
        .collect()
}

/// Comprueba que el manifiesto lo firmó quien tiene la clave de las publicaciones.
fn verificar_firma(manifiesto: &[u8], firma_hex: &str) -> io::Result<()> {
    let clave: [u8; 32] =
        de_hex(CLAVE_PUBLICA)?.try_into().map_err(|_| io::Error::other("Bad public key."))?;
    let clave = VerifyingKey::from_bytes(&clave)
        .map_err(|e| io::Error::other(format!("Bad public key: {e}")))?;
    let firma = de_hex(firma_hex)?;
    let firma = Signature::from_slice(&firma)
        .map_err(|e| io::Error::other(format!("Bad release signature: {e}")))?;
    clave.verify_strict(manifiesto, &firma).map_err(|_| {
        io::Error::other("The release manifest's signature doesn't match. Nothing was changed.")
    })
}

/// El SHA-256 de `archivo` según el manifiesto ya firmado.
fn hash_de(manifiesto: &[u8], archivo: &str) -> io::Result<String> {
    let texto = std::str::from_utf8(manifiesto)
        .map_err(|_| io::Error::other("The release manifest isn't text."))?;
    for linea in texto.lines() {
        let linea = linea.trim_end_matches('\r');
        let Some((hash, nombre)) = linea.split_once("  ") else {
            return Err(io::Error::other("Bad line in the release manifest."));
        };
        if nombre.trim_start_matches('*') != archivo {
            continue;
        }
        let hash = hash.trim().to_ascii_lowercase();
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(io::Error::other("Bad hash in the release manifest."));
        }
        return Ok(hash);
    }
    Err(io::Error::other(format!("{archivo} isn't in the release manifest.")))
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
    fn el_manifiesto_firmado_se_verifica() {
        // Firmado con la clave de publicaciones sobre un manifiesto de ejemplo.
        let manifiesto =
            b"b221d9dbb083a7f33428d7c2a3c3198ae925614d70210e28716ccaa7cd4ddb79  brickslap.exe\n";
        let firma = "8ab821751709a55beaa89053ac775787bddeb1c25b1f1ddfcf39dc5afcc1c4890ae8c09407c4135f31d33d0e7cb54c342593f30cc395b48b5bbf7b35f2b6860d";
        verificar_firma(manifiesto, firma).unwrap();
        assert_eq!(
            hash_de(manifiesto, "brickslap.exe").unwrap(),
            "b221d9dbb083a7f33428d7c2a3c3198ae925614d70210e28716ccaa7cd4ddb79"
        );
        assert!(hash_de(manifiesto, "otro.exe").is_err());
        let mut cambiado = manifiesto.to_vec();
        cambiado[0] = b'0';
        assert!(verificar_firma(&cambiado, firma).is_err());
        assert!(verificar_firma(manifiesto, "00").is_err());
        let otro = b"b221d9dbb083a7f33428d7c2a3c3198ae925614d70210e28716ccaa7cd4ddb79  otro.exe\n";
        assert!(verificar_firma(otro, firma).is_err());
    }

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
