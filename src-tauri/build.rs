fn main() {
    println!("cargo:rerun-if-changed=proto/emulator_controller.proto");
    // gRPC 串流嵌入（v0.3.0）：編譯精簡版 emulator_controller.proto。
    // protoc 用 vendored 版本，建置機免安裝 protoc、workflow 不需修改。
    let protoc = protoc_bin_vendored::protoc_bin_path().expect("vendored protoc 不可用");
    std::env::set_var("PROTOC", protoc);
    tonic_build::configure()
        .build_server(false)
        .compile_protos(
            &["proto/emulator_controller.proto"],
            &["proto"],
        )
        .expect("emulator_controller.proto 編譯失敗");
    tauri_build::build()
}
