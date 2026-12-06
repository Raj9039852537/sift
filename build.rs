fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        if std::path::Path::new("assets/sift.ico").exists() {
            res.set_icon("assets/sift.ico");
        }
        res.set("ProductName", "Sift");
        res.set("FileDescription", "Sift — Small, fast, quiet web browser");
        res.compile().expect("failed to compile Windows resources");
    }
}
