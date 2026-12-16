use std::path::Path;

#[path = "build/nex.rs"]
mod nex;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    nex::generate(
        Path::new("nex-proto"),
        &Path::new(&std::env::var("OUT_DIR")?).join("nex.rs"),
    )?;
    let root = Path::new("npln-proto");
    let mut files = Vec::new();
    collect(&root.join("proto"), &mut files)?;
    collect(&root.join("room"), &mut files)?;
    files.sort();
    println!("cargo:rerun-if-changed=npln-proto");
    let descriptors = protox::compile(&files, [root, &root.join("third_party")])?;
    let out = std::env::var("OUT_DIR")?;
    std::fs::write(
        Path::new(&out).join("descriptors.bin"),
        prost::Message::encode_to_vec(&descriptors),
    )?;
    let methods = descriptors
        .file
        .iter()
        .flat_map(|f| &f.service)
        .flat_map(|s| &s.method);
    let types: std::collections::BTreeSet<_> = methods
        .flat_map(|m| {
            [
                (!m.client_streaming()).then_some(m.input_type()),
                (!m.server_streaming()).then_some(m.output_type()),
            ]
        })
        .flatten()
        .collect();
    let mut summaries = String::new();
    for file in &descriptors.file {
        let package = file.package();
        for message in &file.message_type {
            let name = format!(".{package}.{}", message.name());
            if !package.starts_with("nn.npln.") || !types.contains(name.as_str()) {
                continue;
            }
            let rust = name.replace('.', "::");
            summaries.push_str(&format!(
                "impl Summary for super::proto{rust} {{ #[allow(deprecated)] fn summary(&self) -> String {{\n"
            ));
            let mut fields = Vec::new();
            let mut args = Vec::new();
            for field in &message.field {
                let key = field.name();
                let kind = field.r#type().as_str_name();
                let lower = key.to_ascii_lowercase();
                if kind == "TYPE_BYTES"
                    || [
                        "token",
                        "secret",
                        "key",
                        "password",
                        "credential",
                        "signature",
                        "authorization",
                        "birthmonth",
                        "device_id",
                        "display_name",
                        "user_name",
                    ]
                    .iter()
                    .any(|word| lower.contains(word))
                    || matches!(key, "uri" | "account")
                    || (field.oneof_index.is_some() && !field.proto3_optional())
                {
                    continue;
                }
                let arg = match (field.label().as_str_name(), kind) {
                    ("LABEL_REPEATED", _) => format!("self.r#{key}.len()"),
                    (_, "TYPE_MESSAGE" | "TYPE_GROUP") => continue,
                    (_, "TYPE_STRING") if field.proto3_optional() => {
                        format!("self.r#{key}.as_deref().map(short)")
                    }
                    (_, "TYPE_STRING") => format!("short(&self.r#{key})"),
                    _ => format!("self.r#{key}"),
                };
                fields.push(format!("{key}={{:?}}"));
                args.push(arg);
            }
            if fields.is_empty() {
                summaries.push_str("String::new()");
            } else {
                summaries.push_str(&format!(
                    "format!(\"{}\", {})",
                    fields.join(" "),
                    args.join(",")
                ));
            }
            summaries.push_str("} }\n");
        }
    }
    std::fs::write(Path::new(&out).join("summary.rs"), summaries)?;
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
