//! Live read-only System views. Names do not grant host privileges.

use std::fs;
use std::path::{Path, PathBuf};

/// Check if a symlink target is within the allowed read-only system layout.
///
/// Administrative trees (`sbin`, `usr/sbin`, `usr/local/sbin`) are excluded:
/// agents never need administrative tools, and blocking them removes a
/// roadblock class without costing any usable tool. Ordinary trees (`usr`,
/// `lib`, `lib64`, `bin`, `etc/alternatives`) stay fully available, so every
/// tool an agent needs under `/bin` and `/usr/bin` is reachable at all times.
fn is_within_system_layout(host_root: &Path, target: &Path) -> bool {
    let excluded = ["sbin", "usr/sbin", "usr/local/sbin"];
    let allowed = ["usr", "lib", "lib64", "bin", "etc/alternatives"];

    let relative = match target.strip_prefix(host_root) {
        Ok(rel) => rel,
        Err(_) => return false,
    };

    for dir in excluded {
        if relative.starts_with(dir) {
            return false;
        }
    }

    for dir in allowed {
        if relative.starts_with(dir) {
            return true;
        }
    }

    false
}

/// Resolve a symlink target relative to its source location.
fn resolve_symlink_target(source: &Path, target: &Path) -> PathBuf {
    if target.is_absolute() {
        target.to_path_buf()
    } else {
        source.parent().unwrap_or(Path::new("/")).join(target)
    }
}

/// Validate a symlink target and return an error if it escapes the system layout.
fn validate_symlink_target(host_root: &Path, source: &Path, target: &Path) -> Result<(), String> {
    let resolved = resolve_symlink_target(source, target);

    // Check for recursive symlinks by following the chain with a bounded depth.
    let mut current = source.to_path_buf();
    let mut visited = Vec::new();
    let mut found_loop = false;

    for _ in 0..100 {
        if visited.contains(&current) {
            found_loop = true;
            break;
        }
        visited.push(current.clone());

        match fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                let link_target = fs::read_link(&current)
                    .map_err(|error| format!("cannot read link: {error}"))?;
                current = resolve_symlink_target(&current, &link_target);
            }
            Ok(_) => break,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
            Err(error) => {
                return Err(format!("cannot inspect path: {error}"));
            }
        }
    }

    if found_loop {
        return Err(format!(
            "recursive symlink detected at `{}`",
            source.display()
        ));
    }

    // Check if target is within system layout
    if !is_within_system_layout(host_root, &resolved) {
        return Err(format!(
            "symlink target `{}` escapes read-only system layout",
            target.display()
        ));
    }

    Ok(())
}

/// Whether an administrative destination's host source is a real directory.
///
/// On merged-usr hosts `/sbin` and `/usr/sbin` are alias links into the bound
/// ordinary tree; the alias entry is then skipped (nothing to mask, and the
/// alias target itself is ordinary material the operator wants available).
/// Only a real-directory administrative source is masked, by an empty
/// sandbox-local tmpfs emitted after the parent tree binds.
fn admin_source_is_real_dir(host: &Path, relative: &str) -> bool {
    match fs::symlink_metadata(host.join(relative)) {
        Ok(metadata) => metadata.is_dir() && !metadata.file_type().is_symlink(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(_) => false,
    }
}

fn add_entry(
    arguments: &mut Vec<String>,
    host_root: &Path,
    source: &Path,
    destination: &str,
) -> Result<(), String> {
    let metadata = match fs::symlink_metadata(source) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(format!(
                "cannot inspect System path `{}`: {error}",
                source.display()
            ));
        }
    };
    if metadata.file_type().is_symlink() {
        let target = fs::read_link(source)
            .map_err(|error| format!("cannot read System link `{}`: {error}", source.display()))?;

        validate_symlink_target(host_root, source, &target)?;

        arguments.extend([
            "--symlink".to_owned(),
            target
                .to_str()
                .ok_or_else(|| format!("System link `{}` is not UTF-8", source.display()))?
                .to_owned(),
            destination.to_owned(),
        ]);
    } else if metadata.is_dir() || metadata.is_file() {
        arguments.extend([
            "--ro-bind".to_owned(),
            source
                .to_str()
                .ok_or_else(|| format!("System path `{}` is not UTF-8", source.display()))?
                .to_owned(),
            destination.to_owned(),
        ]);
    } else {
        return Err(format!(
            "System path `{}` is not a directory, regular file or link",
            source.display()
        ));
    }
    Ok(())
}

pub(crate) fn add_host_system_layout(arguments: &mut Vec<String>) -> Result<(), String> {
    add_layout(arguments, Path::new("/"))
}

fn add_layout(arguments: &mut Vec<String>, host: &Path) -> Result<(), String> {
    for relative in ["usr", "lib", "lib64", "bin", "etc/alternatives"] {
        add_entry(
            arguments,
            host,
            &host.join(relative),
            &format!("/{relative}"),
        )?;
    }
    // Administrative trees are blocked, never presented. Bubblewrap refuses
    // mounts on symlink destinations, and on merged-usr hosts every sbin
    // destination is such an alias link into the bound ordinary tree — whose
    // contents are ordinary material the operator explicitly wants available
    // to agents. So an alias or absent administrative source is skipped with
    // nothing emitted; only a real-directory administrative source is masked,
    // by an empty sandbox-local tmpfs emitted after the parent tree binds so
    // it replaces whatever the parent bind exposed. Host administrative
    // material is never bound or symlinked.
    for relative in ["sbin", "usr/sbin", "usr/local/sbin"] {
        if admin_source_is_real_dir(host, relative) {
            arguments.extend(["--tmpfs".to_owned(), format!("/{relative}")]);
        }
    }
    arguments.extend(["--cap-drop".to_owned(), "ALL".to_owned()]);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn live_layout_blocks_admin_trees_and_keeps_ordinary_tools_available() {
        // Merged-usr fixture: sbin destinations are alias links into the
        // bound ordinary tree. Nothing is emitted for them (Bubblewrap
        // refuses mounts on symlink destinations, and the alias target is
        // ordinary material), while ordinary trees stay bound.
        let host = tempfile::tempdir().unwrap();
        fs::create_dir_all(host.path().join("usr/bin")).unwrap();
        fs::write(host.path().join("usr/bin/tool"), "compiler").unwrap();
        symlink("bin", host.path().join("usr/sbin")).unwrap();
        symlink("usr/sbin", host.path().join("sbin")).unwrap();
        let mut arguments = Vec::new();
        add_layout(&mut arguments, host.path()).unwrap();
        assert!(
            arguments
                .windows(3)
                .any(|args| args[0] == "--ro-bind" && args[2] == "/usr"),
            "the ordinary usr tree must stay bound: {arguments:?}"
        );
        for masked in ["/sbin", "/usr/sbin", "/usr/local/sbin"] {
            assert!(
                !arguments.iter().any(|arg| arg == masked),
                "an alias admin destination must emit nothing: {arguments:?}"
            );
        }
        assert!(
            !arguments.windows(3).any(|args| {
                (args[0] == "--ro-bind" || args[0] == "--symlink" || args[0] == "--bind")
                    && args[1].contains("sbin")
            }),
            "no host sbin source may be bound or symlinked: {arguments:?}"
        );
        // The layout builder never enumerates or mutates the host.
        assert_eq!(
            fs::read_link(host.path().join("usr/sbin")).unwrap(),
            Path::new("bin")
        );
        assert_eq!(
            fs::read_to_string(host.path().join("usr/bin/tool")).unwrap(),
            "compiler"
        );
    }

    #[test]
    fn real_admin_directory_sources_are_masked_by_empty_tmpfs_after_parent_binds() {
        // Non-merged fixture: sbin is a real directory inside the bound usr
        // tree carrying administrative material. The parent bind would expose
        // it, so an empty sandbox-local tmpfs masks it, emitted after.
        let host = tempfile::tempdir().unwrap();
        fs::create_dir_all(host.path().join("usr/bin")).unwrap();
        fs::write(host.path().join("usr/bin/tool"), "compiler").unwrap();
        fs::create_dir_all(host.path().join("usr/sbin")).unwrap();
        fs::write(host.path().join("usr/sbin/admintool"), "admin").unwrap();
        let mut arguments = Vec::new();
        add_layout(&mut arguments, host.path()).unwrap();
        assert!(
            arguments
                .windows(2)
                .any(|args| args == ["--tmpfs", "/usr/sbin"]),
            "a real admin directory must be masked: {arguments:?}"
        );
        let mask_position = arguments
            .windows(2)
            .position(|args| args == ["--tmpfs", "/usr/sbin"])
            .unwrap();
        let parent_position = arguments
            .windows(3)
            .position(|args| args[0] == "--ro-bind" && args[2] == "/usr")
            .unwrap();
        assert!(
            mask_position > parent_position,
            "the mask must be emitted after the parent bind: {arguments:?}"
        );
        // Absent and non-directory admin sources emit nothing; no host admin
        // material is bound or symlinked; the host is untouched.
        assert!(
            !arguments.iter().any(|arg| arg == "/sbin"),
            "absent admin destination must emit nothing: {arguments:?}"
        );
        assert!(
            !arguments.windows(3).any(|args| {
                (args[0] == "--ro-bind" || args[0] == "--symlink" || args[0] == "--bind")
                    && args[1].contains("sbin")
            }),
            "no host sbin source may be bound or symlinked: {arguments:?}"
        );
        assert_eq!(
            fs::read_to_string(host.path().join("usr/sbin/admintool")).unwrap(),
            "admin"
        );
    }

    #[test]
    fn valid_symlink_within_ordinary_system_layout_is_accepted() {
        let host = tempfile::tempdir().unwrap();
        fs::create_dir_all(host.path().join("usr/bin")).unwrap();
        fs::write(host.path().join("usr/bin/tool"), "compiler").unwrap();
        // Create a symlink within the ordinary read-only system layout. The
        // parent directory must exist before the symlink can be created.
        fs::create_dir_all(host.path().join("usr/local/bin")).unwrap();
        symlink("../bin/tool", host.path().join("usr/local/bin/tool")).unwrap();
        let mut arguments = Vec::new();
        let result = add_entry(
            &mut arguments,
            host.path(),
            &host.path().join("usr/local/bin/tool"),
            "/usr/local/bin/tool",
        );
        assert!(
            result.is_ok(),
            "valid symlink within ordinary system layout should be accepted; got {:?}",
            result
        );
    }

    #[test]
    fn symlink_into_an_administrative_tree_is_blocked() {
        let host = tempfile::tempdir().unwrap();
        fs::create_dir_all(host.path().join("usr/bin")).unwrap();
        fs::write(host.path().join("usr/bin/tool"), "compiler").unwrap();
        // A link under an administrative tree resolves into the blocked class
        // even when its target sits in an ordinary tree: the admin exclusion
        // is checked first, so no sbin destination ever presents material.
        fs::create_dir_all(host.path().join("usr/sbin")).unwrap();
        symlink("../usr/bin/tool", host.path().join("usr/sbin/tool")).unwrap();
        let mut arguments = Vec::new();
        let result = add_entry(
            &mut arguments,
            host.path(),
            &host.path().join("usr/sbin/tool"),
            "/usr/sbin/tool",
        );
        assert!(
            result.is_err(),
            "a symlink under an administrative tree must be blocked; got {:?}",
            result
        );
    }

    #[test]
    fn symlink_target_escaping_system_directories_is_rejected() {
        let host = tempfile::tempdir().unwrap();
        fs::create_dir_all(host.path().join("usr/bin")).unwrap();
        fs::create_dir_all(host.path().join("etc")).unwrap();
        // Create a symlink that escapes to a writable location (e.g., /tmp)
        symlink("/tmp", host.path().join("etc/escape")).unwrap();
        let mut arguments = Vec::new();
        // The symlink target /tmp is not within the read-only system layout,
        // so it should be rejected to prevent escape.
        let result = add_entry(
            &mut arguments,
            host.path(),
            &host.path().join("etc/escape"),
            "/etc/escape",
        );
        assert!(
            result.is_err(),
            "symlink escaping system directories should be rejected; got {:?}",
            result
        );
    }

    #[test]
    fn symlink_target_pointing_to_writable_grant_is_rejected() {
        let host = tempfile::tempdir().unwrap();
        fs::create_dir_all(host.path().join("usr/bin")).unwrap();
        fs::create_dir_all(host.path().join("etc")).unwrap();
        // Create a symlink that points to a writable grant (e.g., /home)
        symlink("/home", host.path().join("etc/writable")).unwrap();
        let mut arguments = Vec::new();
        // The symlink target /home is a writable grant, not a read-only system
        // directory, so it should be rejected.
        let result = add_entry(
            &mut arguments,
            host.path(),
            &host.path().join("etc/writable"),
            "/etc/writable",
        );
        assert!(
            result.is_err(),
            "symlink pointing to writable grant should be rejected; got {:?}",
            result
        );
    }

    #[test]
    fn recursive_symlink_in_writable_grant_is_detected() {
        let host = tempfile::tempdir().unwrap();
        fs::create_dir_all(host.path().join("usr/bin")).unwrap();
        fs::create_dir_all(host.path().join("etc")).unwrap();
        // Create a recursive symlink
        symlink("recursive", host.path().join("etc/recursive")).unwrap();
        let mut arguments = Vec::new();
        // The recursive symlink should be detected and rejected to prevent
        // infinite loops and potential escape.
        let result = add_entry(
            &mut arguments,
            host.path(),
            &host.path().join("etc/recursive"),
            "/etc/recursive",
        );
        assert!(
            result.is_err(),
            "recursive symlink should be rejected; got {:?}",
            result
        );
    }

    #[test]
    fn symlink_target_outside_host_root_is_rejected() {
        let host = tempfile::tempdir().unwrap();
        fs::create_dir_all(host.path().join("usr/bin")).unwrap();
        fs::create_dir_all(host.path().join("etc")).unwrap();
        // Create a symlink that points outside the host root
        symlink("/outside", host.path().join("etc/outside")).unwrap();
        let mut arguments = Vec::new();
        // The symlink target is outside the host root, so it should be rejected.
        let result = add_entry(
            &mut arguments,
            host.path(),
            &host.path().join("etc/outside"),
            "/etc/outside",
        );
        assert!(
            result.is_err(),
            "symlink pointing outside host root should be rejected; got {:?}",
            result
        );
    }
}
