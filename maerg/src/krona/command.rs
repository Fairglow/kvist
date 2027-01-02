use std::{
    io,
    path::{Path, PathBuf},
};

use super::{Project, project_at};
use crate::cli::{self, Cli};
use clap::{ArgMatches, CommandFactory, FromArgMatches, error::ErrorKind};

pub(crate) fn prepare(
    directory: &Project,
    managed: bool,
    operator: &str,
    arguments: &[String],
) -> io::Result<Option<Cli>> {
    let mut parser = Cli::command();
    let cli = match parser.try_get_matches_from_mut(
        std::iter::once("kvist").chain(arguments.iter().map(String::as_str)),
    ) {
        Ok(matches) => {
            validate(&matches, &parser, &directory.root, operator)?;
            Some(Cli::from_arg_matches(&matches).map_err(io::Error::other)?)
        }
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
            ) =>
        {
            None
        }
        Err(error) => return Err(io::Error::new(io::ErrorKind::InvalidInput, error)),
    };
    if cli
        .as_ref()
        .is_some_and(|cli| cli.format == Some(crate::output_format::OutputFormat::Markdown))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Krona commands support only JSON or YAML output; Markdown is interactive only",
        ));
    }
    let command = cli.as_ref().and_then(|cli| cli.command.as_ref());
    if cli.is_some() && command.is_none() {
        return Err(io::Error::other("Specify a public Kvist command"));
    }
    if let Some(cli::Command::Import {
        repo_url, dest_dir, ..
    }) = command
    {
        let repo_url = repo_url.replace('\\', "/");
        let dest_dir = dest_dir
            .to_str()
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Import destination must be UTF-8",
                )
            })?
            .replace('\\', "/");
        if repo_url.starts_with('-')
            || repo_url.chars().any(char::is_control)
            || dest_dir.starts_with('-')
        {
            return Err(io::Error::other(
                "Use a repository URL and destination, not a Git option",
            ));
        }
        scoped_path(&directory.root, Path::new(&dest_dir))?;
        if let Some((scheme, path)) = repo_url.split_once("://") {
            match scheme {
                "file" if path.starts_with('/') && !path.contains('%') => {
                    scoped_path(&directory.root, Path::new(path))?;
                }
                "git" | "ssh" | "http" | "https" => {}
                _ => return Err(io::Error::other("Use a built-in Git URL protocol")),
            }
        } else if let Some((authority, path)) = repo_url.split_once(':')
            && !authority.contains('/')
        {
            if authority.is_empty() || path.starts_with(':') {
                return Err(io::Error::other(
                    "Git remote helpers are not Kvist commands",
                ));
            }
        } else {
            scoped_path(&directory.root, Path::new(&repo_url))?;
        }
    }
    check_scope(directory, managed)?;
    Ok(cli)
}

pub(crate) fn check_scope(directory: &Project, managed: bool) -> io::Result<()> {
    directory.current()?;
    let root = project_at(&directory.root).map_err(io::Error::other)?;
    if root.as_deref() != managed.then_some(directory.root.as_path()) {
        return Err(io::Error::other(
            "The pinned Kvist scope changed; reopen Krona",
        ));
    }
    Ok(())
}

fn validate(
    matches: &ArgMatches,
    parser: &clap::Command,
    root: &Path,
    operator: &str,
) -> io::Result<()> {
    for id in matches.ids() {
        let id = id.as_str();
        if let Ok(Some(paths)) = matches.try_get_many::<PathBuf>(id) {
            for path in paths {
                scoped_path(root, path)?;
            }
        }
        // Unlike generated plan hashes, waiver reasons must come from the operator.
        if matches!(id, "review_exception" | "exception")
            && let Ok(Some(value)) = matches.try_get_one::<String>(id)
            && (value.is_empty() || !operator.contains(value))
        {
            return Err(io::Error::other(
                "A review exception needs the operator's own rationale in the current request",
            ));
        }
        if id == "allow_host_execution"
            && matches
                .try_get_one::<bool>(id)
                .is_ok_and(|value| value == Some(&true))
            && !operator
                .split_whitespace()
                .any(|word| word.trim_matches('`') == "--allow-host-execution")
        {
            return Err(io::Error::other(
                "The operator must explicitly request --allow-host-execution",
            ));
        }
    }
    if let Some((name, submatches)) = matches.subcommand() {
        let subcommand = parser
            .find_subcommand(name)
            .filter(|command| !command.is_hide_set())
            .ok_or_else(|| io::Error::other("Krona can invoke only public Kvist commands"))?;
        validate(submatches, subcommand, root, operator)?;
    }
    Ok(())
}

fn scoped_path(root: &Path, path: &Path) -> io::Result<()> {
    let absolute = root.join(path);
    let outside = || {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Kvist command paths must stay within the pinned checkout",
        )
    };
    if !absolute.starts_with(root)
        || absolute
            .components()
            .any(|part| part == std::path::Component::ParentDir)
    {
        return Err(outside());
    }
    for ancestor in absolute.ancestors() {
        match ancestor.canonicalize() {
            Ok(path) if path.starts_with(root) => return Ok(()),
            Ok(_) => return Err(outside()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                // An unresolved link is not a missing path we may create.
                if ancestor
                    .symlink_metadata()
                    .is_ok_and(|metadata| metadata.is_symlink())
                {
                    return Err(outside());
                }
            }
            Err(error) => return Err(error),
        }
    }
    Err(outside())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(root: &Path, operator: &str, arguments: &[&str]) -> io::Result<()> {
        let mut parser = Cli::command();
        let matches = parser
            .try_get_matches_from_mut(std::iter::once("kvist").chain(arguments.iter().copied()))
            .map_err(io::Error::other)?;
        validate(&matches, &parser, root, operator)
    }

    #[test]
    fn delegation_accepts_generated_references_but_not_inferred_policy_waivers() {
        let root = tempfile::tempdir().unwrap();
        assert!(
            check(
                root.path(),
                "Accept the changes for the stale components",
                &["component", "accept", "maerg", "skott"]
            )
            .is_ok()
        );
        assert!(check(root.path(), "Help", &["krona-mcp", "."]).is_err());
        assert!(
            check(
                root.path(),
                "Recover interrupted work",
                &["recover", "--all", "--approve", "exact-token"]
            )
            .is_ok()
        );
        assert!(
            check(
                root.path(),
                "Recover interrupted work",
                &["recover", "--all", "--yes"]
            )
            .is_ok()
        );
        assert!(
            check(
                root.path(),
                "Accept src",
                &[
                    "component",
                    "accept",
                    "src",
                    "--review-exception",
                    "Skip review"
                ]
            )
            .is_err()
        );
        assert!(
            check(
                root.path(),
                "Run a prompt",
                &["prompt", "Summarize", "--allow-host-execution"]
            )
            .is_err()
        );
    }

    #[test]
    fn command_paths_cannot_follow_a_worktree_link_outside() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), root.path().join("external")).unwrap();
        for path in ["../new", "external/new"] {
            assert!(
                check(
                    root.path(),
                    "Create a component",
                    &["component", "new", path]
                )
                .is_err()
            );
        }
        assert!(
            check(
                root.path(),
                "Create a component",
                &["component", "new", "local/new"]
            )
            .is_ok()
        );
    }
}
