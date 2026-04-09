fn main() -> Result<(), Box<dyn std::error::Error>> {
    tonic_build::configure()
        .build_server(false) // gateway is a client only
        .build_client(true)
        .compile_protos(&["proto/auth.proto"], &["proto"])?;
    Ok(())
}
