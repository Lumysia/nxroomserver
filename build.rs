use std::path::Path;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = Path::new("npln-proto");
    let mut files = Vec::new();
    collect(&root.join("proto"), &mut files)?;
    collect(&root.join("room"), &mut files)?;
    files.sort();
    println!("cargo:rerun-if-changed=npln-proto");
    let descriptors = protox::compile(&files, [root, &root.join("third_party")])?;
    tonic_prost_build::configure()
        .build_client(true)
        .build_server(true)
        .build_transport(false)
        .compile_fds(descriptors)?;
    Ok(())
}

fn collect(dir: &Path, files: &mut Vec<std::path::PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            collect(&path, files)?;
        } else if path.extension().is_some_and(|e| e == "proto") {
            files.push(path);
        }
    }
    Ok(())
}
