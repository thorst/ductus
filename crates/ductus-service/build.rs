// On Windows: a version resource, so the installer can tell whether the launcher changed (it
// replaces a file with a version only by a higher one).
fn main() {
    println!("cargo:rerun-if-changed=Cargo.toml");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let version = std::env::var("CARGO_PKG_VERSION").unwrap();
    let numbers = format!("{},0", version.split('-').next().unwrap().replace('.', ","));
    let rc = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("version.rc");
    let text = format!(
        r#"1 VERSIONINFO
FILEVERSION {numbers}
PRODUCTVERSION {numbers}
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904b0"
    BEGIN
      VALUE "CompanyName", "Ductus"
      VALUE "FileDescription", "Ductus Integration Engine (service)"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "ductus-service"
      VALUE "OriginalFilename", "ductus-service.exe"
      VALUE "ProductName", "Ductus"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#
    );
    std::fs::write(&rc, text).unwrap();
    embed_resource::compile(&rc, embed_resource::NONE).manifest_optional().unwrap();
}
