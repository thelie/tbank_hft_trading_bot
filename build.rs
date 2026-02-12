fn main() -> Result<(), Box<dyn std::error::Error>> {
    let proto_dir = "proto/investAPI/src/docs/contracts";

    let protos = &[
        format!("{proto_dir}/common.proto"),
        format!("{proto_dir}/instruments.proto"),
        format!("{proto_dir}/marketdata.proto"),
        format!("{proto_dir}/operations.proto"),
        format!("{proto_dir}/orders.proto"),
        format!("{proto_dir}/sandbox.proto"),
        format!("{proto_dir}/stoporders.proto"),
        format!("{proto_dir}/users.proto"),
    ];

    tonic_build::configure()
        .build_server(false)
        .compile_protos(protos, &[proto_dir])?;

    for proto in protos {
        println!("cargo:rerun-if-changed={proto}");
    }

    Ok(())
}
