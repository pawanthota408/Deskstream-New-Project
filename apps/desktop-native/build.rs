fn main() {
    #[cfg(target_os = "windows")]
    {
        let out_dir = std::env::var("OUT_DIR").unwrap();
        let res_path = format!("{out_dir}\\app.res");
        let status = std::process::Command::new("rc.exe")
            .args(["/nologo", "/fo", &res_path, "app.rc"])
            .status();
        if let Ok(s) = status {
            if s.success() {
                println!("cargo:rustc-link-arg-bins={res_path}");
                println!("cargo:rerun-if-changed=app.rc");
                println!("cargo:rerun-if-changed=assets/icon.ico");
            }
        }
    }
}
