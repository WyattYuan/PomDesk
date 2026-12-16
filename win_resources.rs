use std::{env, fs, path::PathBuf};

pub fn link(binary: &str, icon: &str, rc: &str) {
    println!("cargo:rerun-if-changed={icon}");
    println!("cargo:rerun-if-env-changed=RC");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    // embed-resource searches OUT_DIR for assets and names its output after the RC stem.
    fs::copy(icon, out.join("pomdesk.ico")).expect("stage application icon");
    let script = out.join(format!("{binary}.rc"));
    fs::write(&script, rc).expect("write Windows resources");
    embed_resource::compile_for(&script, [binary], embed_resource::NONE)
        .manifest_required()
        .unwrap_or_else(|err| panic!("compile resources for {binary}: {err:?}"));
}

pub fn helper(binary: &str, description: &str, root: &str) {
    let source = format!("{root}/resources.rc");
    println!("cargo:rerun-if-changed={source}");
    let template = fs::read_to_string(source).expect("read shared version resource");
    let mut rc = template
        .split_once("102 DIALOGEX")
        .expect("version before dialogs")
        .0
        .replace("PomDesk.exe", &format!("{binary}.exe"))
        .replace("PomDesk Desktop Organizer", description);
    assert!(
        rc.contains(&format!(
            r#""ProductVersion", "{}\0""#,
            env!("CARGO_PKG_VERSION")
        )),
        "Cargo version must match resources.rc"
    );
    if binary == "pomdesk-settings" {
        // GPUI loads the application's window icon from resource 1 on Windows.
        rc = rc.replace("101 ICON", "1 ICON");
    }
    link(binary, &format!("{root}/assets/pomdesk.ico"), &rc);
    println!("cargo:rustc-link-arg-bin={binary}=/Brepro");
}
