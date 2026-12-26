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
    let Some((registry, project, cwd)) = locate_place(&registry_path, &cwd)? else {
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
    let place = context::is_context_place(&project);
    if let Some(shares) = (!place)
        .then(|| {
            ::daemon::peer::organization_shares(&registry_path, std::path::Path::new(&project.path))
        })
        .flatten()
    {
        package.add_organization(&shares);
    }
    if as_json {
        let value = if place {
            json!({"project": null, "context": project.organization, "sections": package.sections})
        } else {
            json!({"project": project.id, "organization": project.organization, "sections": package.sections})
        };
        println!("{value}");
    } else {
        print!("{}", package.render());
    }
    Ok(())
}

/// The context of the Igris context task this runs in (spec 0027 C3): the
/// daemon names the reserved project id in `IGRIS_PROJECT` and the
/// context in `IGRIS_CONTEXT`, with `IGRIS_TASK_ID`.
pub(super) fn task_context(variable: impl Fn(&str) -> Option<String>) -> Option<String> {
    variable("IGRIS_TASK_ID").filter(|id| igris::domain::task::is_task_id(id))?;
    (variable("IGRIS_PROJECT")?.as_str() == context::CONTEXT_PLACE)
        .then(|| variable("IGRIS_CONTEXT"))
        .flatten()
}

/// Like `locate`, then, outside every checkout, the context place of the
/// workspace that holds `dir` (spec 0027 C1): it stands as a project of
/// id `CONTEXT_PLACE` in that context.
pub(super) fn locate_place(
    registry_path: &Path,
    dir: &Path,
) -> Result<Option<(Registry, Project, PathBuf)>, String> {
    if let Some(found) = locate(registry_path, dir)? {
        return Ok(Some(found));
    }
    let Some(registry) = registry::load_if_exists(registry_path)? else {
        return Ok(None);
    };
    let Some(space) = registry.space_root() else {
        return Ok(None);
    };
    let dir = std::path::absolute(dir)
        .map_err(|error| format!("cannot resolve {}: {error}", dir.display()))?;
    let place = context::context_place(space, &dir)?;
    Ok(place.map(|place| (registry, place, dir)))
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

#[cfg(test)]
mod tests {
    use super::*;
    use igris::domain::space::WorkspaceKind;
    use std::fs;

    #[test]
    fn a_checkout_wins_then_a_context_folder_is_a_place() {
        let dir = std::env::temp_dir().join(format!("igris-cli-place-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let space = dir.join("space");
        igris::application::space::init(&space, WorkspaceKind::Personal, "Doni").expect("init");
        let folder = space.join("contexts/acme");
        fs::create_dir_all(folder.join("notes")).expect("folder");
        fs::write(
            folder.join("context.toml"),
            "type = \"context\"\nschema = 1\nid = \"acme\"\nkind = \"client\"\n",
        )
        .expect("context");
        igris::application::space::check(&space).expect("check");
        let checkout = folder.join("app");
        fs::create_dir_all(&checkout).expect("checkout");
        let registry = dir.join("registry.toml");
        fs::write(
            &registry,
            format!(
                "schema_version = 1\n[machine]\nid = \"m\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n[workspace]\npath = '{}'\n[[projects]]\nid = \"app\"\norganization = \"acme\"\nremote = \"r\"\nrevision = \"main\"\npath = '{}'\n",
                space.display(),
                checkout.display()
            ),
        )
        .expect("registry");
        let (_, project, _) = locate_place(&registry, &checkout)
            .expect("locate")
            .expect("checkout");
        assert_eq!(project.id, "app", "a registered checkout wins");
        let (_, place, cwd) = locate_place(&registry, &folder.join("notes"))
            .expect("locate")
            .expect("context place");
        assert!(context::is_context_place(&place));
        assert_eq!(place.organization, "acme");
        assert_eq!(cwd, folder.join("notes"));
        assert!(
            locate(&registry, &folder.join("notes"))
                .expect("locate")
                .is_none(),
            "commands bound to a checkout still find none"
        );
        assert!(locate_place(&registry, &dir).expect("locate").is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_context_task_names_its_context_beside_the_reserved_project_id() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                pairs
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| (*value).to_owned())
            }
        };
        let task = "20261226-120000-codex-0001";
        assert!(igris::domain::task::is_task_id(task), "a valid task id");
        assert_eq!(
            task_context(env(&[
                ("IGRIS_TASK_ID", "20261226-120000-codex-0001"),
                ("IGRIS_PROJECT", "_context"),
                ("IGRIS_CONTEXT", "acme"),
            ])),
            Some("acme".to_owned())
        );
        assert_eq!(
            task_context(env(&[
                ("IGRIS_TASK_ID", "20261226-120000-codex-0001"),
                ("IGRIS_PROJECT", "app"),
                ("IGRIS_CONTEXT", "acme"),
            ])),
            None,
            "a project task"
        );
        assert_eq!(
            task_context(env(&[
                ("IGRIS_PROJECT", "_context"),
                ("IGRIS_CONTEXT", "acme")
            ])),
            None,
            "not in a task"
        );
    }
}
