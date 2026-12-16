#[path = "../win_resources.rs"]
mod win_resources;

fn main() {
    win_resources::helper("pomdesk-updater", "PomDesk Updater", "..");
    println!("cargo:rustc-link-arg-bin=pomdesk-updater=/MANIFEST:EMBED");
}
