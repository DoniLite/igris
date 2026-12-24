//! `igris group notes G` and `igris group note G TEXT [--area A]...`, with
//! `--organization ORG` when the group has boards in several: the
//! owner reads and writes a group's board (spec 0014 M2) through the
//! daemon, which shares it with the group's other nodes.

use ::daemon::runtime::Paths;
use igris::domain::board::{Entry, render};
use serde_json::json;

use super::parse_path;

pub(crate) fn run(command: &str, args: &[String]) -> Result<(), String> {
    let group = args
        .first()
        .filter(|group| igris::domain::task::is_group_name(group))
        .ok_or_else(|| format!("group {command} needs a group name"))?;
    let paths = Paths::for_registry(&parse_path(args)?)?;
    let path = match super::option_value(args, "--organization") {
        Some(organization) => format!("/v1/groups/{group}/notes?within={organization}"),
        None => format!("/v1/groups/{group}/notes"),
    };
    match command {
        "notes" => {
            let answer = super::task::send(&paths, "GET", &path, None)?;
            let entries: Vec<Entry> =
                serde_json::from_value(answer["entries"].clone()).unwrap_or_default();
            println!("{}", render(group, &entries, entries.len().max(1)));
        }
        "note" => {
            let text = args
                .get(1)
                .filter(|text| !text.starts_with("--"))
                .cloned()
                .unwrap_or_default();
            let areas = areas(args);
            let body = json!({ "text": text, "areas": areas }).to_string();
            super::task::send(&paths, "POST", &path, Some(&body))?;
            println!(
                "{} added to the board of group `{group}`",
                if areas.is_empty() { "note" } else { "claim" }
            );
        }
        _ => return Err(format!("unknown group command `{command}`")),
    }
    Ok(())
}

/// Each `--area` value, in order.
fn areas(args: &[String]) -> Vec<String> {
    args.windows(2)
        .filter(|pair| pair[0] == "--area")
        .map(|pair| pair[1].clone())
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn each_area_is_kept_in_order() {
        let args: Vec<String> = ["g1", "taking it", "--area", "src/a.rs", "--area", "docs"]
            .iter()
            .map(|arg| (*arg).to_owned())
            .collect();
        assert_eq!(super::areas(&args), ["src/a.rs", "docs"]);
    }
}
