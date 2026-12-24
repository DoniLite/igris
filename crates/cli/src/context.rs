use igris::application::{context, registry, session};
use igris::domain::registry::{Project, Registry};
use serde_json::json;
use std::env;
use std::path::{Path, PathBuf};

/// `igris context resolve`: the package a harness reads at session start.
pub(super) fn resolve(args: &[String]) -> Result<(), String> {
    let cwd = match super::option_value(args, "--cwd") {
        Some(path) => PathBuf::from(path),
        None => env::current_dir().map_err(|error| error.to_string())?,
    };
    let super::Locations {
        registry: registry_path,
        policies: policies_dir,
        ..
    } = super::locations(args)?;
    let as_json = args.iter().any(|arg| arg == "--json");
    let Some((registry, project, cwd)) = locate(&registry_path, &cwd)? else {
        if as_json {
            println!(
                "{}",
                json!({"project": null, "message": context::OUTSIDE_PROJECT, "sections": []})
            );
        } else {
            println!("{}", context::OUTSIDE_PROJECT);
        }
        return Ok(());
    };
    let mut package = context::resolve(&context::Inputs {
        memory_root: &session::memory_root(&registry, &registry_path),
        policies_dir: &policies_dir,
        project: &project,
        cwd: &cwd,
        current_session: None,
        space: registry.space_root(),
        limit: registry.package_limit(),
        registry_path: Some(&registry_path),
    })?;
    if let Some(shares) =
        ::daemon::peer::organization_shares(&registry_path, std::path::Path::new(&project.path))
    {
        package.add_organization(&shares);
    }
    if as_json {
        println!(
            "{}",
            json!({"project": project.id, "organization": project.organization, "sections": package.sections})
        );
    } else {
        print!("{}", package.render());
    }
    Ok(())
}

/// The registry and the registered project that contains `dir`, with `dir`
/// made absolute. Nothing when there is no registry or no such project.
pub(super) fn locate(
    registry_path: &Path,
    dir: &Path,
) -> Result<Option<(Registry, Project, PathBuf)>, String> {
    let Some(registry) = registry::load_if_exists(registry_path)? else {
        return Ok(None);
    };
    let dir = std::path::absolute(dir)
        .map_err(|error| format!("cannot resolve {}: {error}", dir.display()))?;
    let project = registry
        .project_containing(&dir.display().to_string())
        .cloned();
    Ok(project.map(|project| (registry, project, dir)))
}
