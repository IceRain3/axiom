use axiom_assets::gltf_import::convert;
use axiom_core::{Error, Result};
use std::path::Path;

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [source, output] = args.as_slice() else {
        return Err(Error(
            "usage: import_gltf <source.gltf|source.glb> <new-output-directory>".into(),
        ));
    };
    let package = convert(Path::new(source))?;
    package.write_new(Path::new(output))?;
    println!(
        "{}",
        serde_json::to_string_pretty(&package.report).map_err(|error| Error(error.to_string()))?
    );
    Ok(())
}
