use std::{
    fs,
    path::Path,
    process::{Command, Output},
};
pub(super) fn compile_specimens(filename: &str, declarations: &str, assignments: &str) -> Output {
    let scratch = tempfile::tempdir().expect("allocate TypeScript fixture directory");
    // The vendored file is an ES module, including the reconnect constant.
    fs::write(scratch.path().join("package.json"), r#"{"type":"module"}"#).unwrap();
    fs::write(scratch.path().join("central-person-link.ts"), declarations).unwrap();
    let compiler_input = scratch.path().join(filename);
    fs::write(&compiler_input, assignments).unwrap();
    Command::new("pnpm")
        .arg("--dir")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../verification"))
        .args([
            "exec",
            "tsc",
            "--ignoreConfig",
            "--strict",
            "--exactOptionalPropertyTypes",
            "--noUncheckedIndexedAccess",
            "--verbatimModuleSyntax",
            "--noEmit",
            "--target",
            "es2024",
            "--module",
            "nodenext",
            "--skipLibCheck",
            "--pretty",
            "false",
        ])
        .arg(compiler_input)
        .output()
        .expect("run verification's TypeScript compiler")
}
