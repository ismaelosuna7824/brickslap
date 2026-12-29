//! Lo que Windows abre en lugar de un .exe reemplazado (IFEO `Debugger`).
//!
//! Argumentos: el programa de reemplazo, el .exe original y los argumentos que recibió el
//! original. Si el reemplazo falta o Windows está en modo seguro, abre el original sin pasar
//! otra vez por IFEO.

use crate::conector;
use crate::registro::ancho;
use std::ffi::OsStr;
use std::io;
use std::path::Path;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::System::Diagnostics::Debug::{
    DebugActiveProcessStop, DebugSetProcessKillOnExit,
};
use windows_sys::Win32::System::Threading::{
    CREATE_SUSPENDED, CreateProcessW, DEBUG_ONLY_THIS_PROCESS, PROCESS_INFORMATION, ResumeThread,
    STARTUPINFOW,
};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CLEANBOOT, SW_SHOWNORMAL};

pub const ARGUMENTO: &str = "--trigger";

/// Si este proceso es el lanzador de IFEO: o trae `--trigger`, o el ejecutable se llama
/// `trigger.exe` (la copia que Windows arranca según `Debugger`).
pub fn es_modo(ejecutable: &Path, primer_argumento: Option<&OsStr>) -> bool {
    primer_argumento == Some(OsStr::new(ARGUMENTO))
        || ejecutable
            .file_name()
            .and_then(|nombre| nombre.to_str())
            .is_some_and(|nombre| nombre.eq_ignore_ascii_case("trigger.exe"))
}

/// `[reemplazo, original, …argumentos del original]`.
pub fn cumplir(argumentos: &[String]) -> i32 {
    let [reemplazo, original, extra @ ..] = argumentos else {
        return 1;
    };
    let seguro = unsafe { GetSystemMetrics(SM_CLEANBOOT) } != 0;
    if !seguro && conector::existe(Path::new(reemplazo)) {
        let parametros = entre_comillas(extra);
        if shell_execute(reemplazo, &parametros) {
            return 0;
        }
    }
    match lanzar_original(original, extra) {
        Ok(()) => 0,
        Err(_) => 1,
    }
}

fn shell_execute(programa: &str, parametros: &str) -> bool {
    let programa = ancho(programa);
    let parametros = ancho(parametros);
    let resultado = unsafe {
        ShellExecuteW(
            null_mut(),
            null(),
            programa.as_ptr(),
            parametros.as_ptr(),
            null(),
            SW_SHOWNORMAL,
        )
    };
    resultado as isize > 32
}

/// Abre el original saltándose IFEO: se crea como depurado, se suelta y se reanuda.
fn lanzar_original(original: &str, extra: &[String]) -> io::Result<()> {
    let linea = match extra.is_empty() {
        true => format!("\"{original}\""),
        false => format!("\"{original}\" {}", entre_comillas(extra)),
    };
    let aplicacion = ancho(original);
    let mut linea = ancho(&linea);
    let inicio = STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, ..Default::default() };
    let mut proceso = PROCESS_INFORMATION::default();
    let creado = unsafe {
        CreateProcessW(
            aplicacion.as_ptr(),
            linea.as_mut_ptr(),
            null(),
            null(),
            0,
            DEBUG_ONLY_THIS_PROCESS | CREATE_SUSPENDED,
            null(),
            null(),
            &inicio,
            &mut proceso,
        )
    };
    if creado == 0 {
        return Err(io::Error::last_os_error());
    }
    unsafe {
        let _ = DebugSetProcessKillOnExit(0);
        let _ = DebugActiveProcessStop(proceso.dwProcessId);
        ResumeThread(proceso.hThread);
        CloseHandle(proceso.hThread);
        CloseHandle(proceso.hProcess);
    }
    Ok(())
}

fn entre_comillas(argumentos: &[String]) -> String {
    argumentos
        .iter()
        .map(|a| {
            if a.is_empty() {
                "\"\"".to_owned()
            } else if a.contains([' ', '\t', '\n', '\r', '"']) {
                format!("\"{}\"", a.replace('"', "\\\""))
            } else {
                a.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}
