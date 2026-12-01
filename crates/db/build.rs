// `sqlx::migrate!` embeds migrations at compile time; a new migration must make the crate recompile.
fn main() {
    println!("cargo:rerun-if-changed=../../migrations");
}
