//! El lanzador de IFEO: abre el reemplazo o cae al original.

use brickslap_core::trigger::cumplir;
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
