fn main() {
    println!("cargo:rerun-if-changed=assets/rustycast.ico");
    let mut r = winresource::WindowsResource::new();
    r.set_icon("assets/rustycast.ico").set("ProductName", "RustyCast").set("FileDescription", "RustyCast");
    r.compile().expect("ressources Windows");
}
