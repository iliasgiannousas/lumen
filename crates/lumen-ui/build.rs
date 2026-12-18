fn main() {
    println!("cargo:rerun-if-changed=../../assets/lumen.ico");
    #[cfg(windows)]
    embed_windows_icon();
}

#[cfg(windows)]
fn embed_windows_icon() {
    let ico_path = std::path::Path::new("../../assets/lumen.ico");
    if ico_path.exists() {
        let mut res = winresource::WindowsResource::new();
        res.set_icon(ico_path.to_str().expect("valid UTF-8 icon path"));
        if let Err(err) = res.compile() {
            panic!("failed to compile Windows icon resource: {err}");
        }
    }
}
