mod win_resources;
use std::{env, fs, path::PathBuf};

fn menu_icons(out: &std::path::Path) {
    use resvg::{
        tiny_skia::{Pixmap, Transform},
        usvg,
    };
    println!("cargo:rerun-if-changed=assets/lucide");
    let mut icons = fs::read_dir("assets/lucide")
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|ext| ext == "svg"))
        .collect::<Vec<_>>();
    icons.sort();
    let mut code = String::new();
    for path in icons {
        let name = path.file_stem().unwrap().to_str().unwrap();
        let id = name.to_ascii_uppercase().replace('-', "_");
        let svg = fs::read(&path).unwrap();
        let tree =
            usvg::Tree::from_data(&svg, &usvg::Options::default()).expect("invalid Lucide SVG");
        code.push_str(&format!("pub const {id}: &[(i32,&[u8])] = &["));
        // Common Windows scaling steps, 100% to 500%. Ship only coverage bytes.
        for size in [18, 23, 27, 32, 36, 41, 45, 54, 63, 72, 90] {
            let mut pixmap = Pixmap::new(size, size).unwrap();
            let scale = size as f32 / tree.size().width();
            resvg::render(
                &tree,
                Transform::from_scale(scale, scale),
                &mut pixmap.as_mut(),
            );
            let alpha = pixmap
                .data()
                .as_chunks::<4>()
                .0
                .iter()
                .map(|p| p[3])
                .collect::<Vec<_>>();
            assert!(alpha.iter().any(|&a| a > 0), "empty icon {name}");
            let file = format!("{name}-{size}.alpha");
            fs::write(out.join(&file), alpha).unwrap();
            code.push_str(&format!("({size},include_bytes!({file:?})),"));
        }
        code.push_str("];\n");
    }
    fs::write(out.join("menu_icons.rs"), code).unwrap();
}

fn main() {
    println!("cargo:rerun-if-changed=app.manifest");
    println!("cargo:rerun-if-changed=resources.rc");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    menu_icons(&out);
    println!("cargo:rerun-if-changed=src/notes.rc");
    let mut rc = fs::read_to_string(root.join("resources.rc")).unwrap();
    let cli = rc
        .split_once("102 DIALOGEX")
        .unwrap()
        .0
        .replace("PomDesk.exe", "pomdesk-cli.exe")
        .replace("PomDesk Desktop Organizer", "PomDesk CLI");
    win_resources::link("pomdesk-cli", "assets/pomdesk.ico", &cli);
    rc.push('\n');
    rc.push_str(&fs::read_to_string(root.join("src/notes.rc")).unwrap());
    win_resources::link("PomDesk", "assets/pomdesk.ico", &rc);
    println!("cargo:rustc-link-arg-bin=PomDesk=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg-bin=PomDesk=/Brepro");
    println!(
        "cargo:rustc-link-arg-bin=PomDesk=/MANIFESTINPUT:{}",
        root.join("app.manifest").display()
    );
}
