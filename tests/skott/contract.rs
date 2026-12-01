//! Public Skott contract cases are added by independent test tasks.

use std::{fmt::Write as _, fs, process::Command};

#[test]
fn list_models_includes_enabled_shared_external_profiles_unless_filtered() {
    let disposable =
        tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).expect("disposable directory");
    let workspace = disposable.path().join("workspace");
    let home = disposable.path().join("home");
    let xdg = disposable.path().join("config");
    fs::create_dir(&workspace).expect("workspace");
    fs::create_dir(&home).expect("isolated home");
    fs::create_dir_all(xdg.join("sav")).expect("shared registry directory");

    let mut registry = String::from("schema_version = 1\n");
    for (id, provider, enabled) in [
        ("contract-copilot", "copilot", true),
        ("contract-gemini", "gemini", true),
        ("contract-disabled", "gemini", false),
    ] {
        writeln!(
            registry,
            r#"
[profiles.{id}]
enabled = {enabled}
[profiles.{id}.backend]
kind = "external-agent"
provider = "{provider}"
executable = "/nonexistent/skott-contract-provider"
arguments = ["{{prompt}}"]
model = "fixture-external-model""#
        )
        .expect("format registry fixture");
    }
    fs::write(xdg.join("sav/registry.toml"), registry).expect("shared registry fixture");

    let config = workspace.join("skott.toml");
    let inline = r#"
schema_version = 1
default_provider = "llama-server"

[[models]]
id = "contract-native"
provider = "llama-server"
base_url = "http://127.0.0.1:9"
model = "fixture-native-model"
"#;
    let list_models = || {
        let output = Command::new(env!("CARGO_BIN_EXE_skott"))
            .current_dir(&workspace)
            .env_clear()
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", &xdg)
            .env("XDG_CONFIG_DIRS", &home)
            .arg("--config")
            .arg(&config)
            .arg("--list-models")
            .output()
            .expect("run Skott model listing");
        assert!(
            output.status.success(),
            "model listing failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).expect("UTF-8 model listing")
    };

    fs::write(&config, inline).expect("inline Skott configuration");
    let unfiltered = list_models();
    for id in ["contract-native", "contract-copilot", "contract-gemini"] {
        assert!(unfiltered.contains(id), "missing {id}: {unfiltered}");
    }
    assert!(!unfiltered.contains("contract-disabled"), "{unfiltered}");

    fs::write(
        &config,
        format!(
            r#"{inline}
[registry]
path = "../config/sav/registry.toml"
profiles = ["contract-copilot"]
"#
        ),
    )
    .expect("filtered Skott configuration");
    let filtered = list_models();
    for id in ["contract-native", "contract-copilot"] {
        assert!(filtered.contains(id), "missing {id}: {filtered}");
    }
    for id in ["contract-gemini", "contract-disabled"] {
        assert!(!filtered.contains(id), "unexpected {id}: {filtered}");
    }
}
