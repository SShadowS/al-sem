//! ⟨TLS-238, review r1 Fable P3-3⟩ `.config/nextest.toml` still selects this
//! binary's slot and gate-script tests. A filter naming the wrong binary or
//! module matches nothing, and nextest says nothing: the `cdo-slot` and
//! `gate-scripts` groups would serialize no test again (the TLS-150 breakage).

/// The filters, spelled with this binary's own name, and the tests they name.
#[test]
fn nextest_config_selects_the_tooling_groups() {
    let root = env!("CARGO_MANIFEST_DIR");
    let toml = std::fs::read_to_string(format!("{root}/.config/nextest.toml")).unwrap();
    let bin = module_path!().split("::").next().unwrap();
    for want in [
        format!(
            "filter = 'binary({bin}) & test(=cdo_slot::cdo_slot_gate_entry_waits_one_deadline_in_all)'\npriority = 70\n"
        ),
        format!("filter = 'binary({bin}) & test(/^cdo_slot::/)'\ntest-group = 'cdo-slot'\n"),
        format!(
            "filter = 'binary({bin}) & test(/^gate_scripts::/) & !test(/^gate_scripts::speed_/)'\ntest-group = 'gate-scripts'\n"
        ),
        // TLS-232: two skip_proven tests at a time.
        format!("filter = 'binary({bin}) & test(/^skip_proven::/)'\ntest-group = 'skip-proven'\n"),
        "skip-proven = { max-threads = 2 }\n".to_string(),
    ] {
        assert!(toml.contains(&want), ".config/nextest.toml lost:\n{want}");
    }
    // The names the filters select exist in this binary.
    let main = std::fs::read_to_string(format!("{root}/tests/{bin}/main.rs")).unwrap();
    assert!(
        main.contains("\nmod cdo_slot;\n")
            && main.contains("\nmod gate_scripts;\n")
            && main.contains("\nmod skip_proven;\n")
    );
    let slot = std::fs::read_to_string(format!("{root}/tests/{bin}/cdo_slot.rs")).unwrap();
    assert!(slot.contains("fn cdo_slot_gate_entry_waits_one_deadline_in_all()"));
}
