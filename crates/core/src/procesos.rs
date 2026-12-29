//! Qué procesos hay, cuánta memoria usan y cómo abrirlos y cerrarlos.

use crate::registro::ancho;
use std::io;
use std::path::Path;
use std::ptr::{null, null_mut};
use windows_sys::Wdk::System::SystemInformation::{
    NtQuerySystemInformation, SystemProcessInformation,
};
use windows_sys::Win32::Foundation::{CloseHandle, STATUS_INFO_LENGTH_MISMATCH};
use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};
use windows_sys::Win32::System::WindowsProgramming::SYSTEM_PROCESS_INFORMATION;
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, SW_SHOWNORMAL, WM_CLOSE,
};

/// Sin estos no hay sesión, escritorio o protección, así que ninguna pieza puede cerrarlos.
const PROTEGIDOS: &[&str] = &[
    "applicationframehost.exe",
    "conhost.exe",
    "consent.exe",
    "csrss.exe",
    "ctfmon.exe",
    "dwm.exe",
    "explorer.exe",
    "fontdrvhost.exe",
    "logonui.exe",
    "lsaiso.exe",
    "lsass.exe",
    "msmpeng.exe",
    "brickslap.exe",
    "runtimebroker.exe",
    "securityhealthservice.exe",
    "services.exe",
    "sihost.exe",
    "smss.exe",
    "svchost.exe",
    "taskhostw.exe",
    "wininit.exe",
    "winlogon.exe",
];

pub fn protegido(nombre: &str) -> bool {
    PROTEGIDOS.contains(&nombre.to_lowercase().as_str())
}

pub struct Proceso {
    pub pid: u32,
    pub nombre: String,
    /// Memoria privada, en bytes.
    pub privada: usize,
}

impl Proceso {
    pub fn es(&self, nombre: &str) -> bool {
        self.nombre.eq_ignore_ascii_case(nombre)
    }

    pub fn cerrar(&self) -> io::Result<()> {
        unsafe {
            let proceso = OpenProcess(PROCESS_TERMINATE, 0, self.pid);
            if proceso.is_null() {
                return Err(io::Error::last_os_error());
            }
            let cerrado = TerminateProcess(proceso, 0) != 0;
            let error = io::Error::last_os_error();
            CloseHandle(proceso);
            if cerrado { Ok(()) } else { Err(error) }
        }
    }
}

/// Lo abre como si fuera desde el escritorio: independiente de este programa.
pub(crate) fn abrir(programa: &Path, argumentos: &str) -> io::Result<()> {
    let programa = ancho(&programa.display().to_string());
    let resultado = unsafe {
        ShellExecuteW(
            null_mut(),
            null(),
            programa.as_ptr(),
            ancho(argumentos).as_ptr(),
            null(),
            SW_SHOWNORMAL,
        )
    };
    if resultado as isize > 32 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

/// Si alguna barra de Explorer (la principal o la de otro monitor) sigue visible. Las ventanas de
/// otros programas, como Smooth, usan la misma clase y no cuentan.
pub fn barra_visible() -> io::Result<bool> {
    let exploradores: Vec<u32> =
        listar()?.into_iter().filter(|p| p.es("explorer.exe")).map(|p| p.pid).collect();
    if exploradores.is_empty() {
        return Ok(false);
    }
    for clase in ["Shell_TrayWnd", "Shell_SecondaryTrayWnd"] {
        let clase = ancho(clase);
        let mut anterior = null_mut();
        loop {
            let ventana = unsafe { FindWindowExW(null_mut(), anterior, clase.as_ptr(), null()) };
            if ventana.is_null() {
                break;
            }
            let mut pid = 0;
            unsafe { GetWindowThreadProcessId(ventana, &mut pid) };
            if exploradores.contains(&pid) && unsafe { IsWindowVisible(ventana) } != 0 {
                return Ok(true);
            }
            anterior = ventana;
        }
    }
    Ok(false)
}

/// Le avisa a la barra de tareas que cambió su lista de íconos fijados.
pub(crate) fn refrescar_barra() {
    // El mensaje que se manda Windows a sí mismo al fijar un ícono.
    const CAMBIARON: u32 = 0x446;
    let mut ventana = null_mut();
    for clase in ["Shell_TrayWnd", "ReBarWindow32", "MSTaskSwWClass"] {
        ventana = unsafe { FindWindowExW(ventana, null_mut(), ancho(clase).as_ptr(), null()) };
        if ventana.is_null() {
            return;
        }
    }
    unsafe { PostMessageW(ventana, CAMBIARON, 0, 0) };
}

/// Pide cerrarse a las ventanas de estas clases, como con su botón de cerrar.
pub(crate) fn cerrar_ventanas(clases: &[String]) {
    for clase in clases {
        let clase = ancho(clase);
        let mut ventana = null_mut();
        loop {
            ventana = unsafe { FindWindowExW(null_mut(), ventana, clase.as_ptr(), null()) };
            if ventana.is_null() {
                break;
            }
            unsafe { PostMessageW(ventana, WM_CLOSE, 0, 0) };
        }
    }
}

/// Una sola consulta al sistema para todos, incluidos los de otras cuentas.
pub fn listar() -> io::Result<Vec<Proceso>> {
    // De a u64 para que las estructuras queden alineadas.
    let mut datos: Vec<u64> = vec![0; 64 * 1024];
    loop {
        let mut largo = 0;
        let estado = unsafe {
            NtQuerySystemInformation(
                SystemProcessInformation,
                datos.as_mut_ptr().cast(),
                (datos.len() * 8) as u32,
                &mut largo,
            )
        };
        match estado {
            0.. => break,
            // Entre una llamada y otra pueden aparecer más procesos.
            STATUS_INFO_LENGTH_MISMATCH => datos.resize(largo as usize / 8 + 8 * 1024, 0),
            otro => return Err(io::Error::other(format!("NtQuerySystemInformation: {otro:#x}"))),
        }
    }

    let mut procesos = Vec::new();
    let mut lugar = datos.as_ptr().cast::<u8>();
    loop {
        let info = unsafe { &*lugar.cast::<SYSTEM_PROCESS_INFORMATION>() };
        if !info.ImageName.Buffer.is_null() {
            let nombre = unsafe {
                std::slice::from_raw_parts(
                    info.ImageName.Buffer,
                    info.ImageName.Length as usize / 2,
                )
            };
            procesos.push(Proceso {
                pid: info.UniqueProcessId as usize as u32,
                nombre: String::from_utf16_lossy(nombre),
                privada: info.PrivatePageCount,
            });
        }
        if info.NextEntryOffset == 0 {
            return Ok(procesos);
        }
        lugar = unsafe { lugar.add(info.NextEntryOffset as usize) };
    }
}
