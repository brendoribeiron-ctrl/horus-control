// Coloca no exe: icone, informacoes de versao (Propriedades > Detalhes) e manifesto.
fn main() {
    println!("cargo:rerun-if-changed=assets/horus.ico");
    println!("cargo:rerun-if-changed=assets/horus.manifest");
    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/horus.ico")
        .set_manifest_file("assets/horus.manifest")
        .set("ProductName", "Horus-control")
        .set("FileDescription", "Horus-control - teclado, mouse e area de transferencia entre PCs")
        .set("CompanyName", "Horus-control (codigo aberto)")
        .set("LegalCopyright", "Licenca MIT - github.com/brendoribeiron-ctrl/horus-control")
        .set("OriginalFilename", "horus-control.exe")
        .set("InternalName", "horus-control");
    res.compile().expect("falha ao compilar os recursos do Windows (icone/versao)");
}
