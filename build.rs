// Puts the icon into the Windows exe. Does nothing for other targets.
fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    embed_resource::compile("assets/app.rc", embed_resource::NONE).manifest_required().unwrap();
}
