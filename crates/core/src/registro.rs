//! Acceso mínimo al registro del usuario, y cambios que se pueden deshacer.

use crate::sistema::{AjusteAntes, Antes, IfeoAntes};
use serde::{Deserialize, Serialize};
use std::io;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_ENUMERATE_SUB_KEYS, KEY_QUERY_VALUE,
    KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey, RegCreateKeyExW, RegDeleteKeyExW,
    RegDeleteValueW, RegEnumKeyExW, RegEnumValueW, RegOpenKeyExW, RegQueryInfoKeyW,
    RegQueryValueExW, RegSetValueExW,
};

pub(crate) fn ancho(texto: &str) -> Vec<u16> {
    texto.encode_utf16().chain([0]).collect()
}

fn resultado(codigo: u32) -> io::Result<()> {
    match codigo {
        ERROR_SUCCESS => Ok(()),
        otro => Err(io::Error::from_raw_os_error(otro as i32)),
    }
}

/// Un valor tal como está guardado: tipo y bytes, sin interpretar.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Valor {
    pub tipo: u32,
    pub datos: Vec<u8>,
}

impl Valor {
    pub fn texto(texto: &str) -> Self {
        Self { tipo: REG_SZ, datos: ancho(texto).into_iter().flat_map(u16::to_le_bytes).collect() }
    }
}

/// El texto de un valor `REG_SZ`, sin el cero del final.
pub(crate) fn texto_sz(valor: &Valor) -> Option<String> {
    if valor.tipo != REG_SZ || !valor.datos.len().is_multiple_of(2) {
        return None;
    }
    let letras: Vec<u16> =
        valor.datos.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes(*b)).collect();
    String::from_utf16(&letras).ok().map(|texto| texto.trim_end_matches('\0').to_owned())
}

struct Clave(HKEY);

impl Drop for Clave {
    fn drop(&mut self) {
        unsafe { RegCloseKey(self.0) };
    }
}

/// Lo del usuario (`HKEY_CURRENT_USER`), lo del equipo (`HKEY_LOCAL_MACHINE`), o una rama para
/// las pruebas.
pub struct Registro {
    del_equipo: bool,
    prefijo: String,
}

impl Registro {
    pub fn usuario() -> Self {
        Self { del_equipo: false, prefijo: String::new() }
    }

    /// Se puede leer siempre; escribir pide administrador.
    pub(crate) fn equipo() -> Self {
        Self { del_equipo: true, prefijo: String::new() }
    }

    /// Todo lo que se lea o escriba queda debajo de `rama`.
    pub fn aislado(rama: &str) -> Self {
        Self { del_equipo: false, prefijo: format!("{rama}\\") }
    }

    fn raiz(&self) -> HKEY {
        if self.del_equipo { HKEY_LOCAL_MACHINE } else { HKEY_CURRENT_USER }
    }

    fn ruta(&self, clave: &str) -> Vec<u16> {
        ancho(&format!("{}{clave}", self.prefijo))
    }

    fn abrir(&self, clave: &str, permisos: u32) -> io::Result<Option<Clave>> {
        let mut abierta: HKEY = null_mut();
        let codigo = unsafe {
            RegOpenKeyExW(self.raiz(), self.ruta(clave).as_ptr(), 0, permisos, &mut abierta)
        };
        if codigo == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        resultado(codigo)?;
        Ok(Some(Clave(abierta)))
    }

    pub fn existe(&self, clave: &str) -> io::Result<bool> {
        Ok(self.abrir(clave, KEY_QUERY_VALUE)?.is_some())
    }

    pub fn leer(&self, clave: &str, nombre: &str) -> io::Result<Option<Valor>> {
        let Some(abierta) = self.abrir(clave, KEY_QUERY_VALUE)? else {
            return Ok(None);
        };
        let nombre = ancho(nombre);
        let (mut tipo, mut largo) = (0, 0);
        let codigo = unsafe {
            RegQueryValueExW(abierta.0, nombre.as_ptr(), null(), &mut tipo, null_mut(), &mut largo)
        };
        if codigo == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        resultado(codigo)?;
        let mut datos = vec![0u8; largo as usize];
        resultado(unsafe {
            RegQueryValueExW(
                abierta.0,
                nombre.as_ptr(),
                null(),
                &mut tipo,
                datos.as_mut_ptr(),
                &mut largo,
            )
        })?;
        datos.truncate(largo as usize);
        Ok(Some(Valor { tipo, datos }))
    }

    pub fn escribir(&self, clave: &str, nombre: &str, valor: &Valor) -> io::Result<()> {
        let mut abierta: HKEY = null_mut();
        resultado(unsafe {
            RegCreateKeyExW(
                self.raiz(),
                self.ruta(clave).as_ptr(),
                0,
                null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                null(),
                &mut abierta,
                null_mut(),
            )
        })?;
        let abierta = Clave(abierta);
        resultado(unsafe {
            RegSetValueExW(
                abierta.0,
                ancho(nombre).as_ptr(),
                0,
                valor.tipo,
                valor.datos.as_ptr(),
                valor.datos.len() as u32,
            )
        })
    }

    pub(crate) fn borrar_valor(&self, clave: &str, nombre: &str) -> io::Result<()> {
        let Some(abierta) = self.abrir(clave, KEY_SET_VALUE)? else {
            return Ok(());
        };
        match unsafe { RegDeleteValueW(abierta.0, ancho(nombre).as_ptr()) } {
            ERROR_FILE_NOT_FOUND => Ok(()),
            codigo => resultado(codigo),
        }
    }

    /// Todos los valores de una clave, con su nombre.
    pub fn valores(&self, clave: &str) -> io::Result<Vec<(String, Valor)>> {
        let Some(abierta) = self.abrir(clave, KEY_ENUMERATE_SUB_KEYS | KEY_QUERY_VALUE)? else {
            return Ok(Vec::new());
        };
        let (mut subclaves, mut valores) = (0, 0);
        resultado(unsafe {
            RegQueryInfoKeyW(
                abierta.0,
                null_mut(),
                null_mut(),
                null(),
                &mut subclaves,
                null_mut(),
                null_mut(),
                &mut valores,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
            )
        })?;
        let mut lista = Vec::new();
        for i in 0..valores {
            let mut nombre = [0u16; 512];
            let mut largo = nombre.len() as u32;
            let codigo = unsafe {
                RegEnumValueW(
                    abierta.0,
                    i,
                    nombre.as_mut_ptr(),
                    &mut largo,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    null_mut(),
                )
            };
            if codigo == ERROR_NO_MORE_ITEMS {
                break;
            }
            resultado(codigo)?;
            let nombre = String::from_utf16_lossy(&nombre[..largo as usize]);
            if let Some(valor) = self.leer(clave, &nombre)? {
                lista.push((nombre, valor));
            }
        }
        Ok(lista)
    }

    /// Los nombres de las subclaves, en el orden en que las da Windows.
    pub(crate) fn subclaves(&self, clave: &str) -> io::Result<Vec<String>> {
        let Some(abierta) = self.abrir(clave, KEY_ENUMERATE_SUB_KEYS | KEY_QUERY_VALUE)? else {
            return Ok(Vec::new());
        };
        let mut cantidad = 0;
        resultado(unsafe {
            RegQueryInfoKeyW(
                abierta.0,
                null_mut(),
                null_mut(),
                null(),
                &mut cantidad,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
            )
        })?;
        let mut nombres = Vec::new();
        for i in 0..cantidad {
            let mut buf = [0u16; 256];
            let mut largo = buf.len() as u32;
            let codigo = unsafe {
                RegEnumKeyExW(
                    abierta.0,
                    i,
                    buf.as_mut_ptr(),
                    &mut largo,
                    null(),
                    null_mut(),
                    null_mut(),
                    null_mut(),
                )
            };
            if codigo == ERROR_SUCCESS {
                nombres.push(String::from_utf16_lossy(&buf[..largo as usize]));
            } else if codigo != ERROR_NO_MORE_ITEMS {
                resultado(codigo)?;
            }
        }
        Ok(nombres)
    }

    /// Borra la clave solo si no le queda ningún valor ni subclave.
    pub fn borrar_si_vacia(&self, clave: &str) -> io::Result<()> {
        let Some(abierta) = self.abrir(clave, KEY_QUERY_VALUE)? else {
            return Ok(());
        };
        let (mut subclaves, mut valores) = (0, 0);
        resultado(unsafe {
            RegQueryInfoKeyW(
                abierta.0,
                null_mut(),
                null_mut(),
                null(),
                &mut subclaves,
                null_mut(),
                null_mut(),
                &mut valores,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
            )
        })?;
        drop(abierta);
        if subclaves > 0 || valores > 0 {
            return Ok(());
        }
        resultado(unsafe { RegDeleteKeyExW(self.raiz(), self.ruta(clave).as_ptr(), 0, 0) })
    }
}

/// Un valor que queremos escribir.
pub struct Escritura {
    pub clave: String,
    pub nombre: String,
    pub valor: Valor,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cambio {
    pub clave: String,
    pub nombre: String,
    pub antes: Option<Valor>,
    pub despues: Valor,
}

/// Lo que había antes de tocar nada; alcanza para volver atrás.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Respaldo {
    pub cambios: Vec<Cambio>,
    /// Claves que no existían, de la más externa a la más interna.
    pub claves_creadas: Vec<String>,
}

impl Respaldo {
    pub fn tomar(registro: &Registro, plan: Vec<Escritura>) -> io::Result<Self> {
        let mut respaldo = Self::default();
        for Escritura { clave, nombre, valor } in plan {
            let cortes = clave.match_indices('\\').map(|(i, _)| i).chain([clave.len()]);
            for corte in cortes {
                let parte = &clave[..corte];
                if !respaldo.claves_creadas.iter().any(|c| c == parte) && !registro.existe(parte)? {
                    respaldo.claves_creadas.push(parte.to_owned());
                }
            }
            let antes = registro.leer(&clave, &nombre)?;
            respaldo.cambios.push(Cambio { clave, nombre, antes, despues: valor });
        }
        Ok(respaldo)
    }

    pub fn aplicar(&self, registro: &Registro) -> io::Result<()> {
        self.cambios.iter().try_for_each(|c| registro.escribir(&c.clave, &c.nombre, &c.despues))
    }

    /// Vuelve atrás. Lo que otro programa haya cambiado después se respeta, y repetirlo no
    /// hace daño: así también sirve si la aplicación se cortó a la mitad.
    pub fn revertir(&self, registro: &Registro) -> io::Result<()> {
        for cambio in self.cambios.iter().rev() {
            if registro.leer(&cambio.clave, &cambio.nombre)?.as_ref() != Some(&cambio.despues) {
                continue;
            }
            match &cambio.antes {
                Some(antes) => registro.escribir(&cambio.clave, &cambio.nombre, antes)?,
                None => registro.borrar_valor(&cambio.clave, &cambio.nombre)?,
            }
        }
        self.claves_creadas.iter().rev().try_for_each(|clave| registro.borrar_si_vacia(clave))
    }

    /// Cuántos valores ya no son los que escribimos.
    pub fn alterados(&self, registro: &Registro) -> io::Result<usize> {
        let mut total = 0;
        for cambio in &self.cambios {
            if registro.leer(&cambio.clave, &cambio.nombre)?.as_ref() != Some(&cambio.despues) {
                total += 1;
            }
        }
        Ok(total)
    }

    fn lineas_reg(&self, texto: &mut String, propias: &[&str]) {
        for cambio in &self.cambios {
            *texto += &format!("\r\n[HKEY_CURRENT_USER\\{}]\r\n", cambio.clave);
            *texto += &match cambio.nombre.as_str() {
                "" => "@=".to_owned(),
                nombre => {
                    format!("\"{}\"=", nombre.replace('\\', "\\\\").replace('"', "\\\""))
                }
            };
            *texto += &match &cambio.antes {
                None => "-\r\n".to_owned(),
                Some(valor) => {
                    let bytes: Vec<_> = valor.datos.iter().map(|b| format!("{b:02x}")).collect();
                    format!("hex({:x}):{}\r\n", valor.tipo, bytes.join(","))
                }
            };
        }
        for clave in propias.iter().filter(|p| self.claves_creadas.iter().any(|c| c == *p)) {
            *texto += &format!("\r\n[-HKEY_CURRENT_USER\\{clave}]\r\n");
        }
    }
}

/// El regreso como archivo `.reg`, para usarlo sin este programa. Los servicios vuelven a su
/// modo de inicio y arrancan al reiniciar.
/// `propias`: claves que se pueden borrar enteras si las creamos nosotros.
pub fn archivo_reg<'a>(
    respaldos: impl Iterator<Item = &'a Respaldo>,
    propias: &[&str],
    servicios: impl Iterator<Item = &'a Antes>,
    ajustes: impl Iterator<Item = &'a AjusteAntes>,
    ifeos: impl Iterator<Item = &'a IfeoAntes>,
) -> Vec<u8> {
    let mut texto = String::from("Windows Registry Editor Version 5.00\r\n");
    respaldos.for_each(|respaldo| respaldo.lineas_reg(&mut texto, propias));
    for Antes { nombre, inicio, .. } in servicios {
        texto += &format!(
            "\r\n[HKEY_LOCAL_MACHINE\\SYSTEM\\CurrentControlSet\\Services\\{nombre}]\r\n\
             \"Start\"=dword:{inicio:08x}\r\n"
        );
    }
    for AjusteAntes { ajuste, antes, .. } in ajustes {
        let valor = antes.map_or("-".to_owned(), |antes| format!("dword:{antes:08x}"));
        texto += &format!(
            "\r\n[HKEY_LOCAL_MACHINE\\{}]\r\n\"{}\"={valor}\r\n",
            ajuste.clave, ajuste.nombre
        );
    }
    for IfeoAntes { exe, antes, .. } in ifeos {
        let clave = crate::sistema::clave_ifeo(exe);
        let valor = match antes {
            None => "-\r\n".to_owned(),
            Some(texto) => {
                let valor = Valor::texto(texto);
                let bytes: Vec<_> = valor.datos.iter().map(|b| format!("{b:02x}")).collect();
                format!("hex({:x}):{}\r\n", valor.tipo, bytes.join(","))
            }
        };
        texto += &format!("\r\n[HKEY_LOCAL_MACHINE\\{clave}]\r\n\"Debugger\"={valor}");
    }
    [0xFEFF].into_iter().chain(texto.encode_utf16()).flat_map(u16::to_le_bytes).collect()
}
