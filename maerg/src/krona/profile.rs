use std::{
    io::{self, BufRead, Write},
    path::Path,
    time::{Duration, Instant},
};

use sav::{
    CancellationToken, LocalModelProvider,
    registry::{Registry, RegistryPaths, ResolvedProfile},
};
use skott::krona::NavigatorProfile;

const GUIDANCE: &str = "Use `kvist agent list` to inspect profiles or `kvist agent setup` to configure a native model. For model-independent work use `kvist bark` or direct `kvist` commands.";

pub(super) fn select(root: Option<&Path>) -> io::Result<Option<NavigatorProfile>> {
    let registry = registry(root).map_err(|error| {
        io::Error::other(format!(
            "Cannot load Krona agent configuration: {error}. {GUIDANCE}"
        ))
    })?;
    let mut input = crate::interruptible_stdin::interruptible_reader();
    let mut output = io::stdout();
    match select_from(&registry, &mut input, &mut output) {
        Err(error) if error.kind() == io::ErrorKind::Interrupted => Ok(None),
        result => result,
    }
}

fn select_from(
    registry: &Registry,
    input: &mut impl BufRead,
    output: &mut impl Write,
) -> io::Result<Option<NavigatorProfile>> {
    let mut candidates: Vec<_> = registry
        .profiles()
        .filter(|profile| profile.profile.enabled && profile.native().is_ok())
        .collect();
    let preferred = ["navigator", "krona-fallback"];
    for role in preferred {
        let Some((_, binding)) = registry.role_bindings().find(|(name, _)| *name == role) else {
            continue;
        };
        let Some(index) = candidates
            .iter()
            .position(|profile| profile.name == binding.profile)
        else {
            writeln!(
                output,
                "Krona cannot use {role} profile '{}': disabled, non-native, or already checked.",
                binding.profile
            )?;
            continue;
        };
        if let Some(profile) = check(candidates.remove(index), output)? {
            return Ok(Some(profile));
        }
    }

    let mut active = loaded_profile(&candidates)?;
    while !candidates.is_empty() {
        let index = if let Some(index) = active.take() {
            writeln!(output, "Reusing the already-loaded Krona model.")?;
            index
        } else if candidates.len() == 1 {
            0
        } else {
            writeln!(output, "Choose an agent for Krona:")?;
            for (index, profile) in candidates.iter().enumerate() {
                let native = profile.native().map_err(io::Error::other)?;
                writeln!(
                    output,
                    "  {}. {} ({}, {})",
                    index + 1,
                    profile.name,
                    native.model,
                    native.base_url
                )?;
            }
            loop {
                write!(output, "Agent number (Enter to cancel): ")?;
                output.flush()?;
                let mut line = String::new();
                if input.read_line(&mut line)? == 0 || line.trim().is_empty() {
                    return Ok(None);
                }
                if let Ok(number) = line.trim().parse::<usize>()
                    && (1..=candidates.len()).contains(&number)
                {
                    break number - 1;
                }
                writeln!(
                    output,
                    "Select a number between 1 and {}.",
                    candidates.len()
                )?;
            }
        };
        if let Some(profile) = check(candidates.remove(index), output)? {
            return Ok(Some(profile));
        }
    }

    fn loaded_profile(candidates: &[&ResolvedProfile]) -> io::Result<Option<usize>> {
        if candidates.len() < 2 {
            return Ok(None);
        }
        let deadline = Instant::now() + Duration::from_secs(4);
        let cancel = CancellationToken::new();
        let mut endpoints = Vec::new();
        let mut selected = None;
        for (index, profile) in candidates.iter().enumerate() {
            let native = profile.native().map_err(io::Error::other)?;
            let key = (native.provider, native.base_url.as_str());
            let loaded =
                if let Some((_, found)) = endpoints.iter().find(|(endpoint, _)| *endpoint == key) {
                    found
                } else {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return Ok(None);
                    }
                    let found = match native
                        .transport_bounded(remaining.min(Duration::from_secs(1)), 1024 * 1024)
                        .and_then(|transport| transport.loaded_model(&cancel))
                    {
                        Ok(found) => found,
                        Err(error) => {
                            tracing::debug!(%error, "Krona loaded-model discovery unavailable");
                            None
                        }
                    };
                    endpoints.push((key, found));
                    &endpoints[endpoints.len() - 1].1
                };
            if sav::take_interrupted() {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "Krona active model discovery cancelled",
                ));
            }
            if let Some(loaded) = loaded
                && (loaded == &native.model
                    || (native.provider == LocalModelProvider::Ollama
                        && native
                            .model
                            .rsplit('/')
                            .next()
                            .is_some_and(|name| !name.contains([':', '@']))
                        && loaded.strip_suffix(":latest") == Some(native.model.as_str())))
                && selected.replace(index).is_some()
            {
                return Ok(None);
            }
        }
        Ok(selected)
    }

    Err(io::Error::other(format!(
        "Krona needs a reachable, enabled native agent. {GUIDANCE}"
    )))
}

fn check(
    profile: &ResolvedProfile,
    output: &mut impl Write,
) -> io::Result<Option<NavigatorProfile>> {
    let native = profile.native().map_err(io::Error::other)?;
    writeln!(
        output,
        "Checking Krona agent '{}' ({}, {}; synthetic prompt only; Ctrl+C cancels)…",
        profile.name, native.model, native.base_url,
    )?;
    output.flush()?;
    match NavigatorProfile::verify(profile.clone()) {
        Ok(profile) => Ok(Some(profile)),
        Err(error) if error.kind() == io::ErrorKind::Interrupted => Err(error),
        Err(error) => {
            writeln!(output, "Krona agent '{}': {error}", profile.name)?;
            Ok(None)
        }
    }
}

fn registry(root: Option<&Path>) -> io::Result<Registry> {
    let Some(root) = root else {
        return RegistryPaths {
            user: sav::registry::default_registry_path(),
            ..RegistryPaths::default()
        }
        .load()
        .map_err(io::Error::other);
    };
    let mut paths = RegistryPaths::for_project(root);
    for file in [root.join(".kvist/config.toml"), root.join("kvist.toml")] {
        let text = match crate::file_io::read_text_bounded(&file, 64 * 1024) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        let table = text.parse::<toml::Table>().map_err(|_| {
            io::Error::other("Cannot read the project registry declaration: invalid TOML")
        })?;
        if let Some(registry) = table.get("agent").and_then(|agent| agent.get("registry"))
            && let Some(path) = registry.get("path")
        {
            let path = path
                .as_str()
                .ok_or_else(|| io::Error::other("agent.registry.path must be a string"))?;
            paths.explicit = file.parent().map(|base| base.join(path));
            break;
        }
    }
    paths.load().map_err(io::Error::other)
}

pub(crate) fn selected(root: Option<&Path>, name: &str) -> io::Result<ResolvedProfile> {
    let profile = registry(root)?.resolve(name).map_err(|_| {
        io::Error::other(format!(
            "The selected Krona profile is no longer configured. {GUIDANCE}"
        ))
    })?;
    if !profile.profile.enabled || profile.native().is_err() {
        return Err(io::Error::other(format!(
            "The selected Krona profile is no longer enabled and native. {GUIDANCE}"
        )));
    }
    Ok(profile)
}
