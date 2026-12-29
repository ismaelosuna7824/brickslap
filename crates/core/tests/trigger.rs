//! El lanzador de IFEO: abre el reemplazo o cae al original.

use brickslap_core::trigger::{ARGUMENTO, cumplir, es_modo};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn salida(nombre: &str) -> PathBuf {
    std::env::temp_dir().join(format!("brickslap-trigger-{}-{nombre}.txt", std::process::id()))
}

fn esperar(ruta: &PathBuf, esperado: &str) -> String {
    let limite = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(texto) = fs::read_to_string(ruta)
            && texto.trim() == esperado
        {
            return texto;
        }
        assert!(Instant::now() < limite, "no apareció {} con {esperado}", ruta.display());
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn comando(salida: &Path, texto: &str) -> Vec<String> {
    vec!["/c".into(), format!("echo {texto}>{}", salida.display())]
}

#[test]
fn reconoce_el_modo_por_nombre_o_bandera() {
    let trigger = Path::new(r"C:\Program Files\Brickslap\trigger.exe");
    let app = Path::new(r"C:\Users\ismae\Downloads\brickslap.exe");
    let arg = |texto: &str| std::ffi::OsString::from(texto);
    // IFEO la arranca por su nombre y argumentos; la app normal no debe entrar en ese modo.
    assert!(es_modo(trigger, Some(arg(r"C:\Program Files\Argus\argus.exe").as_os_str())));
    assert!(es_modo(trigger, None));
    assert!(es_modo(app, Some(arg(ARGUMENTO).as_os_str())));
    assert!(!es_modo(app, Some(arg(r"C:\Program Files\Argus\argus.exe").as_os_str())));
    assert!(!es_modo(app, None));
}

#[test]
fn abre_el_reemplazo_con_los_argumentos_del_original() {
    let cmd = std::env::var("ComSpec").unwrap();
    let original = r"C:\Windows\System32\where.exe";
    let salida = salida("reemplazo");
    let _ = fs::remove_file(&salida);
    let mut args = vec![cmd, original.to_owned()];
    args.extend(comando(&salida, "reemplazo"));
    assert_eq!(cumplir(&args), 0);
    assert_eq!(esperar(&salida, "reemplazo").trim(), "reemplazo");
    let _ = fs::remove_file(&salida);
}

#[test]
fn si_falta_el_reemplazo_abre_el_original() {
    let cmd = std::env::var("ComSpec").unwrap();
    let falta = std::env::temp_dir().join("brickslap-no-existe.exe");
    let salida = salida("original");
    let _ = fs::remove_file(&salida);
    let mut args = vec![falta.display().to_string(), cmd];
    args.extend(comando(&salida, "original"));
    assert_eq!(cumplir(&args), 0);
    assert_eq!(esperar(&salida, "original").trim(), "original");
    let _ = fs::remove_file(&salida);
}
