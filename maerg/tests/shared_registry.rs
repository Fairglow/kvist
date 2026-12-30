use std::fs;

use maerg::config::{self, Role};

#[test]
fn role_profile_is_shared_structured_pinned_and_digest_bound() {
    let directory = tempfile::tempdir_in(".").unwrap();
    let root = directory.path().canonicalize().unwrap();
    let registry = root.join("providers.toml");
    fs::write(&registry, "schema_version = 1\n[profiles.coder.backend]\nkind = \"native\"\nprovider = \"ollama\"\nmodel = \"shared-model\"\n").unwrap();
    fs::write(root.join("kvist.toml"), "schema_version = 1\ncomponent_root = \"src\"\n[agent.registry]\npath = \"providers.toml\"\n[agent.roles.developer]\nprofile = \"coder\"\n").unwrap();
    let loaded = config::load(&root).unwrap();
    let resolved = loaded.agent.resolve_role_profile(Role::Developer).unwrap();
    assert_eq!(resolved.native().unwrap().model, "shared-model");
    assert_eq!(
        loaded.agent.developer.resolved_profile.as_ref(),
        Some(resolved)
    );
    let digest = loaded.agent.source.digest.clone();
    fs::write(
        &registry,
        fs::read_to_string(&registry)
            .unwrap()
            .replace("shared-model", "changed"),
    )
    .unwrap();
    assert_eq!(
        loaded
            .agent
            .resolve_named_profile("coder")
            .unwrap()
            .native()
            .unwrap()
            .model,
        "shared-model"
    );
    assert_ne!(config::load(&root).unwrap().agent.source.digest, digest);
}

const SHARED_MODELS: &str = r#"schema_version = 1
[profiles.coder.backend]
kind = "native"
provider = "ollama"
model = "native-coder"
[profiles.fallback.backend]
kind = "native"
provider = "llama-server"
model = "native-fallback"
[profiles.external.backend]
kind = "external-agent"
provider = "copilot"
executable = "/not/executed"
model = "remote-model"
"#;

fn shared_binding(registry: &str) -> String {
    format!(
        "[agent.registry]\npath = \"{registry}\"\n\
         [agent.roles.architect]\nprofile = \"coder\"\n\
         [agent.roles.developer]\nprofile = \"fallback\"\n\
         [agent.roles.security-reviewer]\nprofile = \"coder\"\n"
    )
}

fn legacy_binding(name: &str, model: &str) -> String {
    format!(
        "[agent.profiles.{name}]\nprovider = \"custom\"\nmodel = \"{model}\"\n\
         command = \"/not/executed {{prompt}}\"\n"
    )
}

fn list_fixture() -> tempfile::TempDir {
    let directory = tempfile::tempdir_in(".").unwrap();
    fs::write(
        directory.path().join("kvist.toml"),
        "schema_version = 1\ncomponent_root = \"src\"\n",
    )
    .unwrap();
    directory
}

fn agent_list(root: &std::path::Path) -> serde_json::Value {
    let root = root.canonicalize().unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_kvist"))
        .args(["agent", "list"])
        .current_dir(&root)
        .env("HOME", &root)
        .env("XDG_CONFIG_HOME", root.join("user-config"))
        .env("KVIST_CONFIG_PATH", root.join("user.toml"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).expect("agent list emits one JSON value")
}

fn listed_profiles(listing: &serde_json::Value) -> Vec<&serde_json::Value> {
    listing["profiles"]
        .as_array()
        .unwrap_or_else(|| panic!("profiles is an array: {listing}"))
        .iter()
        .collect()
}

fn profile_named<'a>(listing: &'a serde_json::Value, name: &str) -> Option<&'a serde_json::Value> {
    listed_profiles(listing)
        .into_iter()
        .find(|profile| profile["name"].as_str() == Some(name))
}

fn profile_names(listing: &serde_json::Value) -> Vec<String> {
    listed_profiles(listing)
        .iter()
        .map(|profile| profile["name"].as_str().unwrap_or_default().to_owned())
        .collect()
}

#[test]
fn shared_agent_list_renders_one_authoritative_catalogue_and_scoped_role_bindings() {
    for global_shared in [false, true] {
        let directory = list_fixture();
        let root = directory.path().canonicalize().unwrap();
        let config_path = root.join("kvist.toml");
        let registry_path = root.join("providers.toml");
        fs::write(&registry_path, SHARED_MODELS).unwrap();
        let config = "schema_version = 1\ncomponent_root = \"src\"\n".to_owned()
            + &shared_binding("providers.toml");
        fs::write(&config_path, &config).unwrap();
        if global_shared {
            fs::write(
                root.join("user-providers.toml"),
                SHARED_MODELS.replace("native-coder", "global-model")
                    + "\n[profiles.global-unrelated.backend]\nkind = \"native\"\n\
                       provider = \"ollama\"\nmodel = \"global-model\"\n",
            )
            .unwrap();
            fs::write(
                root.join("user.toml"),
                shared_binding("user-providers.toml"),
            )
            .unwrap();
        } else {
            fs::write(
                root.join("user.toml"),
                legacy_binding("global-unrelated", "global-model"),
            )
            .unwrap();
        }
        let listing = agent_list(&root);
        // Exactly the shared registry's profiles, once each, sourced
        // from the selected registry file. When a second registry is
        // also configured its copies are listed as ineffective, so
        // select by source path, not by name alone.
        for id in ["coder", "fallback", "external"] {
            let profile = listed_profiles(&listing)
                .into_iter()
                .find(|profile| {
                    profile["name"].as_str() == Some(id)
                        && profile["source"]["path"].as_str()
                            == Some(registry_path.to_string_lossy().as_ref())
                })
                .unwrap_or_else(|| panic!("{id} is sourced from the selected registry: {listing}"));
            assert_eq!(
                profile["source"]["path"].as_str(),
                Some(registry_path.to_string_lossy().as_ref()),
                "{id} is sourced from the selected registry: {listing}"
            );
            assert_eq!(
                profile["source"]["scope"].as_str(),
                Some("shared"),
                "{id} scope: {listing}"
            );
            assert_eq!(profile["effective"], true, "{id} is effective: {listing}");
            assert_eq!(profile["registry_backed"], true, "{id}: {listing}");
        }
        // The effective catalogue is the shared registry's profiles,
        // name-sorted; legacy globals appear only as ineffective.
        let effective: Vec<String> = listed_profiles(&listing)
            .iter()
            .filter(|profile| profile["effective"] == serde_json::Value::Bool(true))
            .map(|profile| profile["name"].as_str().unwrap_or_default().to_owned())
            .collect();
        assert_eq!(
            effective,
            vec!["coder", "external", "fallback"],
            "one authoritative catalogue: {listing}"
        );
        // Role bindings are recorded as the profiles' references.
        let referenced_by = |profile: &str, role: &str| {
            profile_named(&listing, profile)
                .and_then(|profile| profile["references"].as_array())
                .is_some_and(|references| {
                    references
                        .iter()
                        .any(|reference| reference["role"].as_str() == Some(role))
                })
        };
        assert!(referenced_by("coder", "Architect"), "{listing}");
        assert!(referenced_by("coder", "SecurityReviewer"), "{listing}");
        assert!(referenced_by("fallback", "Developer"), "{listing}");
        let external = listed_profiles(&listing)
            .into_iter()
            .find(|profile| {
                profile["name"].as_str() == Some("external")
                    && profile["source"]["path"].as_str()
                        == Some(registry_path.to_string_lossy().as_ref())
            })
            .expect("external from the selected registry");
        assert_eq!(external["backend"], "external-agent", "{listing}");
        assert_eq!(external["provider"], "copilot", "{listing}");
        assert_eq!(external["model"], "remote-model", "{listing}");
        // Every profile from the unselected registry is ineffective.
        assert!(
            listed_profiles(&listing)
                .iter()
                .filter(|profile| profile["source"]["path"].as_str()
                    != Some(registry_path.to_string_lossy().as_ref()))
                .all(|profile| profile["effective"] == serde_json::Value::Bool(false)),
            "unselected registry is ineffective: {listing}"
        );
        assert_eq!(fs::read_to_string(config_path).unwrap(), config);
        assert_eq!(fs::read_to_string(registry_path).unwrap(), SHARED_MODELS);
    }
}

#[test]
fn agent_list_uses_the_selected_shared_user_source_without_legacy_empty_warning() {
    let directory = list_fixture();
    let root = directory.path().canonicalize().unwrap();
    fs::write(root.join("user-providers.toml"), SHARED_MODELS).unwrap();
    let user_path = root.join("user.toml");
    fs::write(&user_path, shared_binding("user-providers.toml")).unwrap();
    let listing = agent_list(&root);
    // The selected shared source is the user configuration's registry.
    let coder = profile_named(&listing, "coder").expect("coder listed");
    assert_eq!(
        coder["source"]["path"].as_str(),
        Some(root.join("user-providers.toml").to_string_lossy().as_ref()),
        "{listing}"
    );
    assert_eq!(
        coder["source"]["scope"].as_str(),
        Some("shared"),
        "{listing}"
    );
    assert_eq!(coder["effective"], true, "{listing}");
    let fallback = profile_named(&listing, "fallback").expect("fallback listed");
    assert!(
        fallback["references"]
            .as_array()
            .is_some_and(|references| references
                .iter()
                .any(|reference| reference["role"].as_str() == Some("Developer"))),
        "developer -> fallback: {listing}"
    );
    assert_eq!(
        profile_names(&listing)
            .iter()
            .filter(|name| *name == "coder")
            .count(),
        1,
        "{listing}"
    );
}

#[test]
fn agent_list_uses_the_selected_project_local_shared_source_instead_of_global_models() {
    let directory = list_fixture();
    let root = directory.path().canonicalize().unwrap();
    fs::write(root.join("providers.toml"), SHARED_MODELS).unwrap();
    fs::create_dir(root.join(".kvist")).unwrap();
    let local_path = root.join(".kvist/config.toml");
    fs::write(&local_path, shared_binding("../providers.toml")).unwrap();
    fs::write(
        root.join("user.toml"),
        legacy_binding("global-unrelated", "global-model"),
    )
    .unwrap();
    let listing = agent_list(&root);
    // The project-local `.kvist/config.toml` selection wins over the
    // global legacy binding.
    let coder = profile_named(&listing, "coder").expect("coder listed");
    assert_eq!(
        coder["source"]["path"].as_str(),
        Some(root.join("providers.toml").to_string_lossy().as_ref()),
        "{listing}"
    );
    let fallback = profile_named(&listing, "fallback").expect("fallback listed");
    assert!(
        fallback["references"]
            .as_array()
            .is_some_and(|references| references
                .iter()
                .any(|reference| reference["role"].as_str() == Some("Developer"))),
        "developer -> fallback: {listing}"
    );
    // The global legacy binding is not effective under the local selection.
    if let Some(global) = profile_named(&listing, "global-unrelated") {
        assert_eq!(global["effective"], false, "{listing}");
    }
    assert_eq!(
        profile_names(&listing)
            .iter()
            .filter(|name| *name == "coder")
            .count(),
        1,
        "{listing}"
    );
}

#[test]
fn shared_agent_list_with_no_enabled_profiles_does_not_fall_through_to_legacy_models() {
    let directory = list_fixture();
    let root = directory.path();
    fs::write(root.join("providers.toml"), "schema_version = 1\n").unwrap();
    fs::write(
        root.join("kvist.toml"),
        "schema_version = 1\ncomponent_root = \"src\"\n\
         [agent.registry]\npath = \"providers.toml\"\n",
    )
    .unwrap();
    fs::write(
        root.join("user.toml"),
        legacy_binding("global-unrelated", "global-model"),
    )
    .unwrap();
    let listing = agent_list(root);
    // An empty shared registry lists no effective profiles and does
    // not fall through to the legacy global binding.
    assert!(
        listed_profiles(&listing)
            .iter()
            .all(|profile| profile["effective"] == serde_json::Value::Bool(false)),
        "no effective profiles: {listing}"
    );
    if let Some(global) = profile_named(&listing, "global-unrelated") {
        assert_eq!(global["effective"], false, "{listing}");
    }
}

#[test]
fn legacy_agent_list_preserves_explicit_project_and_user_profile_scopes() {
    let directory = list_fixture();
    let root = directory.path().canonicalize().unwrap();
    fs::write(
        root.join("kvist.toml"),
        "schema_version = 1\ncomponent_root = \"src\"\n".to_owned()
            + &legacy_binding("project-local", "project-model"),
    )
    .unwrap();
    let user_path = root.join("user.toml");
    fs::write(
        &user_path,
        legacy_binding("global-unrelated", "global-model"),
    )
    .unwrap();
    let listing = agent_list(&root);
    // Legacy bindings keep their explicit scopes: the project-local
    // profile is sourced from the project configuration and the
    // global one from the user configuration, and no shared registry
    // is involved.
    let project_local = profile_named(&listing, "project-local").expect("project-local listed");
    assert_eq!(
        project_local["source"]["path"].as_str(),
        Some(root.join("kvist.toml").to_string_lossy().as_ref()),
        "{listing}"
    );
    assert_eq!(
        project_local["source"]["scope"].as_str(),
        Some("project"),
        "{listing}"
    );
    assert_eq!(project_local["model"], "project-model", "{listing}");
    let global = profile_named(&listing, "global-unrelated").expect("global-unrelated listed");
    assert_eq!(
        global["source"]["path"].as_str(),
        Some(user_path.to_string_lossy().as_ref()),
        "{listing}"
    );
    assert_eq!(
        global["source"]["scope"].as_str(),
        Some("user"),
        "{listing}"
    );
    assert!(
        listed_profiles(&listing)
            .iter()
            .all(|profile| profile["registry_backed"] == serde_json::Value::Bool(false)),
        "no shared registry involved: {listing}"
    );
}
