// Horus-control - feito por Brendo/Pocoyo (github.com/brendoribeiron-ctrl/horus-control). Licenca MIT.
// O tauri-build coloca no exe o icone, as informacoes de versao (Propriedades > Detalhes)
// e o manifesto, e embute a interface (pasta ui/).
fn main() {
    println!("cargo:rerun-if-changed=assets/horus.manifest");
    let win = tauri_build::WindowsAttributes::new().app_manifest(include_str!("assets/horus.manifest"));
    tauri_build::try_build(tauri_build::Attributes::new().windows_attributes(win))
        .expect("falha ao preparar a interface e os recursos do Windows");
}
