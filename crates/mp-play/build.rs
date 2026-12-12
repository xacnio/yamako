// Compiles the Play protos with protox (pure Rust), so no `protoc` is needed.
fn main() {
    let files = ["proto/v1/GooglePlay.proto", "proto/v1/AcquireApp.proto"];
    for f in &files {
        println!("cargo:rerun-if-changed={f}");
    }
    let fds = protox::compile(files, ["proto"]).expect("compile protos");
    prost_build::Config::new()
        .compile_fds(fds)
        .expect("generate rust from protos");
}
