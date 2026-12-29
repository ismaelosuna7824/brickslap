//! El ícono y los datos que Windows muestra del programa, también al pedir permiso.

fn main() {
    println!("cargo:rerun-if-changed=brickslap.rc");
    println!("cargo:rerun-if-changed=../../assets/icon.ico");
    let version = std::env::var("CARGO_PKG_VERSION").unwrap();
    let numeros = version.split('-').next().unwrap().replace('.', ",");
    let datos = [format!("NUMEROS={numeros},0"), format!("VERSION=\"{version}\"")];
    embed_resource::compile("brickslap.rc", &datos).manifest_optional().unwrap();
}
