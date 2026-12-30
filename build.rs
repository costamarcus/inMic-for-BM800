//! Ícone e dados de versão do executável do Windows.
fn main() {
    println!("cargo:rerun-if-changed=assets/inmic.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut r = winresource::WindowsResource::new();
    r.set_icon("assets/inmic.ico")
        .set("ProductName", "inMic for BM800")
        .set("FileDescription", "inMic for BM800")
        .set("CompanyName", "InCube")
        .set("LegalCopyright", "© 2026 InCube");
    r.compile().expect("falha ao gravar o ícone no executável");
}
