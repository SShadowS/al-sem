//! ⟨TLS-279⟩ Every shipped binary answers `--version` with the package version, which a
//! nightly build extends with its commit (`X.Y.Z+nightly.YYYYMMDD.<sha12>`).
//!
//! Proofs: clap's `version` dropped from al-call-hierarchy's `Args` ->
//! `al_call_hierarchy_prints_its_version` (red: clap rejects `--version`); aldump's
//! `--version` arm removed -> `aldump_prints_its_version` (red: it reads `--version` as a
//! workspace path).

fn version_of(bin: &str, name: &str) {
    let out = std::process::Command::new(bin)
        .arg("--version")
        .output()
        .unwrap();
    assert!(out.status.success(), "{name} --version failed: {out:?}");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        format!("{name} {}", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn alsem_prints_its_version() {
    version_of(env!("CARGO_BIN_EXE_alsem"), "al-sem");
}

#[test]
fn al_call_hierarchy_prints_its_version() {
    version_of(env!("CARGO_BIN_EXE_al-call-hierarchy"), "al-call-hierarchy");
}

#[test]
fn aldump_prints_its_version() {
    version_of(env!("CARGO_BIN_EXE_aldump"), "aldump");
}
