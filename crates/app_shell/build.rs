//! On Windows the program carries its icon, which Explorer, the taskbar and
//! shortcuts show. Every build carries the recipes under `docs/recipes/`,
//! which agents find through `search` and `describe`.

fn main() {
    println!("cargo::rerun-if-changed=assets/icon/printcad.ico");
    embed("recipes", "recipes.rs");
    embed("", "guides.rs");
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("assets/icon/printcad.ico");
        if let Err(err) = resource.compile() {
            println!("cargo::warning=the program goes without its icon: {err}");
        }
    }
}

/// Embed the Markdown files directly in a directory, in name order.
fn embed(folder: &str, output: &str) {
    let manifest = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let docs = manifest.join("../../docs");
    let dir = docs.join(folder);
    // Watched: the recipes folder, or while there is none the docs folder
    // it would appear in (a path that does not exist reruns every build).
    let watched = if dir.is_dir() { &dir } else { &docs };
    println!("cargo::rerun-if-changed={}", watched.display());
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "md"))
        .collect();
    files.sort();
    let mut out = String::from("&[\n");
    for path in files {
        let stem = path.file_stem().unwrap().to_string_lossy().to_string();
        let relative = path.strip_prefix(&manifest).unwrap();
        out.push_str(&format!(
            "    ({stem:?}, include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/\", {:?}))),\n",
            relative.to_string_lossy()
        ));
    }
    out.push(']');
    let target = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join(output);
    std::fs::write(target, out).expect("the reference list is written");
}
