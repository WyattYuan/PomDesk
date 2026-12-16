#[path = "../win_resources.rs"]
mod win_resources;

fn main() {
    // GPUI loads the application's window icon from resource 1 on Windows.
    win_resources::link(
        "pomdesk-settings",
        "../assets/pomdesk.ico",
        r#"1 ICON "pomdesk.ico""#,
    );
    println!("cargo:rustc-link-arg-bin=pomdesk-settings=/Brepro");
}
