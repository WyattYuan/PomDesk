use std::{env, fs, path::PathBuf, process::Command};

pub fn link(binary: &str, icon: &str, rc: &str) {
    println!("cargo:rerun-if-changed={icon}");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let out = out.join(binary);
    fs::create_dir_all(&out).unwrap();
    fs::copy(icon, out.join("pomdesk.ico")).unwrap();
    fs::write(out.join("resources.rc"), rc).unwrap();
    let status = ["llvm-rc.exe", "rc.exe"].iter().find_map(|tool| {
        Command::new(tool)
            .current_dir(&out)
            .args(["/c", "65001", "/fo", "pomdesk.res", "resources.rc"])
            .status()
            .ok()
    });
    assert!(
        status.is_some_and(|s| s.success()),
        "Install llvm-rc or use the Windows SDK developer shell"
    );
    println!(
        "cargo:rustc-link-arg-bin={binary}={}",
        out.join("pomdesk.res").display()
    );
}
