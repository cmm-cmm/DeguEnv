fn main() {
    #[cfg(windows)]
    {
        let icon = "assets/DeguEnv_Brand_Kit/ico/deguenv.ico";
        println!("cargo:rerun-if-changed={icon}");
        if std::path::Path::new(icon).is_file() {
            let mut res = winresource::WindowsResource::new();
            res.set_icon(icon);
            res.set("ProductName", "DeguEnv");
            res.set(
                "FileDescription",
                "DeguEnv — Universal Development Environment Manager",
            );
            res.set("CompanyName", "KonexForge");
            res.set("OriginalFilename", "deguenv.exe");
            if let Err(err) = res.compile() {
                println!("cargo:warning=Skipped Windows icon resource: {err}");
            }
        }
    }
}
