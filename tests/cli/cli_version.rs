//! ⟨TLS-279⟩ Every shipped binary answers `--version` with the package version, which a
//! nightly build extends with its commit (`X.Y.Z+nightly.YYYYMMDD.<sha12>`). ⟨TLS-512⟩ A second
//! line names the grammar commit it was built with; `-V` prints the first line alone.
//!
//! Proofs: clap's `version` dropped from al-call-hierarchy's `Args` ->
//! `al_call_hierarchy_prints_its_version` (red: clap rejects `--version`); aldump's
//! `--version` arm removed -> `aldump_prints_its_version` (red: it reads `--version` as a
//! workspace path).

fn version_of(bin: &str, name: &str) {
    let says = |flag: &str| {
        let out = std::process::Command::new(bin).arg(flag).output().unwrap();
        assert!(out.status.success(), "{name} {flag} failed: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let first = format!("{name} {}\n", env!("CARGO_PKG_VERSION"));
    let grammar = include_str!("../../tree-sitter-al.commit").trim();
    assert_eq!(
        says("--version"),
        format!("{first}tree-sitter-al {grammar}\n")
    );
    assert_eq!(says("-V"), first);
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
