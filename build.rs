fn main() {
    println!("cargo:rerun-if-changed=assets/sidewheel.rc");
    println!("cargo:rerun-if-changed=assets/sidewheel.ico");
    println!("cargo:rerun-if-changed=assets/sidewheel.manifest");
    embed_resource::compile("assets/sidewheel.rc", embed_resource::NONE)
        .manifest_required()
        .expect("failed to compile Windows resources");
}
