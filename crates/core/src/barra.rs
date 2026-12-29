//! El ícono del Explorador fijado en la barra de tareas. La barra lo abre sin mirar el registro,
//! así que en su lista se pone, en el mismo lugar, un acceso directo al reemplazo.

use crate::Programa;
use crate::conector::entre_comillas;
use serde::{Deserialize, Serialize};
use std::io;
use std::path::Path;
use windows::Win32::Foundation::E_UNEXPECTED;
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize, IPersistFile, IPersistStream, STREAM_SEEK_END, STREAM_SEEK_SET,
};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::{
    ILGetSize, IShellLinkDataList, IShellLinkW, SHCreateMemStream, SHParseDisplayName,
    SLDF_ALLOW_LINK_TO_LINK, ShellLink,
};
use windows::core::{Error, HSTRING, Interface, Result};

/// El archivo del ícono fijado; se llama igual en todos los idiomas.
pub(crate) const ARCHIVO: &str = "File Explorer.lnk";
/// Dónde guarda la lista, en el registro del usuario.
pub(crate) const LISTA: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Taskband";
/// Dónde guarda los accesos directos, desde `%APPDATA%`.
pub(crate) const CARPETA: &str = r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar";

/// Crea en `archivo` un acceso directo a `programa`.
pub(crate) fn acceso(programa: &Programa, archivo: &Path) -> io::Result<()> {
    Ok(en_com(|| guardar(programa, archivo))?)
}

fn guardar(programa: &Programa, archivo: &Path) -> Result<()> {
    unsafe {
        let acceso: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        match &programa.aumid {
            // Una app empaquetada se abre por su id, y así trae su ícono.
            Some(aumid) => {
                let mut lugar = std::ptr::null_mut();
                let nombre = HSTRING::from(format!(r"shell:AppsFolder\{aumid}"));
                SHParseDisplayName(&nombre, None, &mut lugar, 0, None)?;
                let puesto = acceso.SetIDList(lugar);
                CoTaskMemFree(Some(lugar.cast()));
                puesto?;
            }
            None => {
                acceso.SetPath(&HSTRING::from(programa.ruta.as_path()))?;
                acceso.SetArguments(&HSTRING::from(entre_comillas(&programa.argumentos, "")))?;
            }
        }
        acceso.SetDescription(&HSTRING::from(programa.nombre.as_str()))?;
        let datos: IPropertyStore = acceso.cast()?;
        datos.SetValue(&PKEY_AppUserModel_ID, &PROPVARIANT::from(id(programa).as_str()))?;
        datos.Commit()?;
        acceso.cast::<IPersistFile>()?.Save(&HSTRING::from(archivo), true)
    }
}

/// Con qué nombre figura el programa en la barra. Las ventanas de una app empaquetada quedan
/// debajo de su ícono.
pub(crate) fn id(programa: &Programa) -> String {
    programa.aumid.clone().unwrap_or_else(|| format!("Brickslap.{}", programa.conector))
}

/// Una entrada de la lista de la barra y el archivo al que apunta.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entrada {
    pub(crate) archivo: String,
    ubicacion: Vec<u8>,
    resuelto: Vec<u8>,
}

impl Entrada {
    /// La que le corresponde a un acceso directo que ya está en la carpeta de los fijados.
    pub(crate) fn nueva(acceso: &Path, id: &str) -> io::Result<Self> {
        let armar = || {
            let mut lugar = std::ptr::null_mut();
            let ubicacion = unsafe {
                SHParseDisplayName(&HSTRING::from(acceso), None, &mut lugar, 0, None)?;
                let largo = ILGetSize(Some(lugar)) as usize;
                let datos = std::slice::from_raw_parts(lugar.cast::<u8>(), largo).to_vec();
                CoTaskMemFree(Some(lugar.cast()));
                datos
            };
            let ubicacion = con_id(&ubicacion, id).ok_or_else(|| Error::from(E_UNEXPECTED))?;
            let resuelto = resolver(&ubicacion)?;
            Ok((ubicacion, resuelto))
        };
        let (ubicacion, resuelto) = en_com(armar)?;
        let archivo = acceso.file_name().unwrap_or_default().to_string_lossy().into_owned();
        Ok(Self { archivo, ubicacion, resuelto })
    }
}

/// Pone `nueva` en el lugar de la entrada de `archivo`. Devuelve los dos valores de la lista
/// (`Favorites` y `FavoritesResolve`) y la entrada que estaba, o `None` si no figura.
///
/// `Favorites` es una fila de `[tipo: u8][largo: u32][ubicación]` que termina en `0xFF`, y
/// `FavoritesResolve` tiene para cada una `[largo: u32][acceso directo]`.
pub(crate) fn reemplazar(
    lista: &[u8],
    resueltos: &[u8],
    archivo: &str,
    nueva: &Entrada,
) -> Option<([Vec<u8>; 2], Entrada)> {
    let nombre: Vec<u8> = archivo.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
    let (mut desde, mut resuelto) = (0, 0);
    let (hasta, fin) = loop {
        if *lista.get(desde)? == 0xFF {
            return None;
        }
        let hasta = desde + 5 + u32_en(lista, desde + 1)?;
        let fin = resuelto + 4 + u32_en(resueltos, resuelto)?;
        if lista.get(desde + 5..hasta)?.windows(nombre.len()).any(|parte| parte == nombre) {
            break (hasta, fin);
        }
        (desde, resuelto) = (hasta, fin);
    };
    let estaba = Entrada {
        archivo: archivo.to_owned(),
        ubicacion: lista[desde + 5..hasta].to_vec(),
        resuelto: resueltos.get(resuelto + 4..fin)?.to_vec(),
    };
    let largo = |datos: &[u8]| (datos.len() as u32).to_le_bytes();
    let Entrada { ubicacion: u, resuelto: r, .. } = nueva;
    let valores = [
        [&lista[..=desde], &largo(u), u, &lista[hasta..]].concat(),
        [&resueltos[..resuelto], &largo(r), r, &resueltos[fin..]].concat(),
    ];
    Some((valores, estaba))
}

fn u32_en(datos: &[u8], lugar: usize) -> Option<usize> {
    Some(u32::from_le_bytes(datos.get(lugar..lugar + 4)?.try_into().ok()?) as usize)
}

fn u16_en(datos: &[u8], lugar: usize) -> Option<usize> {
    Some(u16::from_le_bytes(datos.get(lugar..lugar + 2)?.try_into().ok()?).into())
}

/// Le agrega a una ubicación el id de aplicación, en un bloque al final de su última parte. Sin
/// él, la barra no sabe de qué programa es el ícono.
fn con_id(ubicacion: &[u8], id: &str) -> Option<Vec<u8>> {
    // Una fila de partes que empiezan con su largo; un largo cero la termina.
    let (mut parte, mut siguiente) = (0, u16_en(ubicacion, 0)?);
    while u16_en(ubicacion, siguiente)? > 0 {
        (parte, siguiente) = (siguiente, siguiente + u16_en(ubicacion, siguiente)?);
    }
    // [largo: u16][versión: u16][firma: u32][2: u16][id en UTF-16 con cero][primer bloque: u16]
    let mut bloque = vec![0, 0, 0, 0, 0x1D, 0x00, 0xEF, 0xBE, 2, 0];
    bloque.extend(id.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
    // Los bloques terminan todos diciendo dónde empieza el primero.
    bloque.extend(ubicacion.get(siguiente.checked_sub(2)?..siguiente)?);
    let largo = u16::try_from(bloque.len()).ok()?;
    bloque[..2].copy_from_slice(&largo.to_le_bytes());
    let largo_parte = u16::try_from(siguiente - parte + bloque.len()).ok()?;
    let mut nueva = [&ubicacion[..siguiente], &bloque, &ubicacion[siguiente..]].concat();
    nueva[parte..parte + 2].copy_from_slice(&largo_parte.to_le_bytes());
    Some(nueva)
}

/// El acceso directo que la barra guarda junto a cada ubicación.
fn resolver(ubicacion: &[u8]) -> Result<Vec<u8>> {
    unsafe {
        let acceso: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let opciones: IShellLinkDataList = acceso.cast()?;
        // La ubicación ya es un acceso directo; sin esto apuntaría a lo que abre.
        opciones.SetFlags(opciones.GetFlags()? | SLDF_ALLOW_LINK_TO_LINK.0 as u32)?;
        acceso.SetIDList(ubicacion.as_ptr().cast())?;
        let salida = SHCreateMemStream(None).ok_or_else(Error::from_thread)?;
        acceso.cast::<IPersistStream>()?.Save(&salida, true)?;
        let mut largo = 0;
        salida.Seek(0, STREAM_SEEK_END, Some(&mut largo))?;
        salida.Seek(0, STREAM_SEEK_SET, None)?;
        let mut datos = vec![0u8; largo as usize];
        salida.Read(datos.as_mut_ptr().cast(), datos.len() as u32, None).ok()?;
        Ok(datos)
    }
}

fn en_com<T>(trabajo: impl FnOnce() -> Result<T>) -> Result<T> {
    let iniciado = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
    let resultado = trabajo();
    if iniciado {
        unsafe { CoUninitialize() };
    }
    resultado
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn entrada(archivo: &str, resuelto: &[u8]) -> Entrada {
        let nombre: Vec<u8> =
            archivo.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
        let largo = (4 + nombre.len()) as u16;
        let ubicacion = [&largo.to_le_bytes()[..], &nombre, &[2, 0], &[0, 0]].concat();
        Entrada { archivo: archivo.into(), ubicacion, resuelto: resuelto.into() }
    }

    fn valores(entradas: &[&Entrada]) -> [Vec<u8>; 2] {
        let (mut lista, mut resueltos) = (Vec::new(), Vec::new());
        for Entrada { ubicacion, resuelto, .. } in entradas {
            lista.push(0);
            lista.extend((ubicacion.len() as u32).to_le_bytes());
            lista.extend(ubicacion);
            resueltos.extend((resuelto.len() as u32).to_le_bytes());
            resueltos.extend(resuelto);
        }
        lista.push(0xFF);
        [lista, resueltos]
    }

    #[test]
    fn cambia_una_entrada_sin_tocar_las_demas_y_vuelve_igual() {
        let (a, original) = (entrada("A.lnk", b"aaa"), entrada(ARCHIVO, b"explorador"));
        let (b, nueva) =
            (entrada("B.lnk", b""), entrada("Files.lnk", b"mucho mas largo que antes"));
        let antes = valores(&[&a, &original, &b]);
        let (despues, estaba) = reemplazar(&antes[0], &antes[1], ARCHIVO, &nueva).unwrap();
        assert_eq!(despues, valores(&[&a, &nueva, &b]));
        assert_eq!(estaba, original);
        let (vuelta, _) = reemplazar(&despues[0], &despues[1], "Files.lnk", &estaba).unwrap();
        assert_eq!(vuelta, antes);
    }

    #[test]
    fn una_lista_rota_o_sin_el_icono_no_se_toca() {
        let nueva = entrada("Files.lnk", b"x");
        let [entera, resueltos] = valores(&[&entrada("Otro.lnk", b"otro")]);
        for lista in [&entera[..], &entera[..12], &[], &[0xFF], &[0, 255, 255, 255, 255]] {
            assert!(reemplazar(lista, &resueltos, ARCHIVO, &nueva).is_none());
        }
        assert!(reemplazar(&entera, &[9, 0], "Otro.lnk", &nueva).is_none());
    }

    #[test]
    fn el_id_queda_dentro_de_la_ultima_parte() {
        let ubicacion = [&[4, 0, 9, 9][..], &[6, 0, 7, 7, 0x1C, 0], &[0, 0]].concat();
        let con = con_id(&ubicacion, "Id").unwrap();
        let bloque = [18, 0, 0, 0, 0x1D, 0, 0xEF, 0xBE, 2, 0, b'I', 0, b'd', 0, 0, 0, 0x1C, 0];
        assert_eq!(con, [&[4, 0, 9, 9][..], &[24, 0, 7, 7, 0x1C, 0], &bloque, &[0, 0]].concat());
    }
}
