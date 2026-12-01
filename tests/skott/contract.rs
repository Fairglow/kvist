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

#[test]
fn list_models_lists_paired_copilot_once_and_rejects_invalid_pairings() {
    let disposable =
        tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).expect("disposable directory");
    let home = disposable.path().join("home");
    let xdg = disposable.path().join("config");
    fs::create_dir(&home).expect("isolated home");
    fs::create_dir_all(xdg.join("sav")).expect("shared registry directory");

    let paired_id = "contract-paired-copilot";
    let local_id = "contract-local-inference";
    fs::write(
        xdg.join("sav/registry.toml"),
        format!(
            r#"schema_version = 1
[profiles.{paired_id}]
enabled = true
[profiles.{paired_id}.backend]
kind = "external-agent"
provider = "copilot"
executable = "/nonexistent/skott-contract-hosted"
arguments = ["{{prompt}}"]
model = "fixture-hosted-model"
"#
        ),
    )
    .expect("shared registry fixture");

    let config = disposable.path().join("skott.toml");
    let list_models = |launcher_id: &str, inference_model: Option<&str>| {
        let mut contents = format!(
            r#"schema_version = 1
default_provider = "llama-server"

[registry]
path = "config/sav/registry.toml"

[[models]]
id = "{local_id}"
provider = "llama-server"
model = "fixture-local-model"
base_url = "http://127.0.0.1:9"

[external_acp."{launcher_id}"]
executable = "/nonexistent/skott-contract-pinned"
sha256 = "sha256:0000000000000000000000000000000000000000000000000000000000000000"
arguments = ["--acp"]
"#
        );
        if let Some(model) = inference_model {
            writeln!(contents, "inference_model = \"{model}\"").expect("format inference binding");
        }
        fs::write(&config, contents).expect("Skott configuration");
        Command::new(env!("CARGO_BIN_EXE_skott"))
            .current_dir(disposable.path())
            .env_clear()
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", &xdg)
            .env("XDG_CONFIG_DIRS", &home)
            .arg("--config")
            .arg(&config)
            .arg("--list-models")
            .output()
            .expect("run Skott model listing")
    };

    let paired = list_models(paired_id, Some(local_id));
    assert!(
        paired.status.success(),
        "model listing failed: {}",
        String::from_utf8_lossy(&paired.stderr)
    );
    let listing = String::from_utf8(paired.stdout).expect("UTF-8 model listing");
    assert_eq!(
        listing
            .lines()
            .filter(|line| line.contains(paired_id))
            .count(),
        1,
        "expected one entry for the paired launcher: {listing}"
    );

    let duplicate = list_models(local_id, Some(local_id));
    assert!(
        !duplicate.status.success(),
        "a launcher cannot reuse a native model ID"
    );
    let unbound = list_models(paired_id, None);
    assert!(
        !unbound.status.success(),
        "a paired Copilot launcher must bind a local inference model"
    );
}
