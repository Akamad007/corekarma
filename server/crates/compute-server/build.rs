fn main() {
    // migrate! embeds the known files. Cargo must also notice newly added SQL.
    println!("cargo:rerun-if-changed=migrations");
}
