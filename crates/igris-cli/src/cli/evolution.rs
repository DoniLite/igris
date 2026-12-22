use std::path::PathBuf;

use super::option_value;

pub(super) fn export(args: &[String]) -> Result<(), String> {
    let source = option_value(args, "--source")
        .ok_or_else(|| "evolve export requires --source PATH".to_owned())?;
    let sync_root = option_value(args, "--sync-root")
        .ok_or_else(|| "evolve export requires --sync-root PATH".to_owned())?;
    let base = option_value(args, "--base")
        .ok_or_else(|| "evolve export requires --base REVISION".to_owned())?;
    let plan =
        igris_evolution::plan_export(&PathBuf::from(source), &PathBuf::from(sync_root), &base)?;

    println!("upstream base: {}", plan.base_commit);
    println!("source head:   {}", plan.head_commit);
    println!("commits:       {}", plan.patch_count);
    println!("destination:   {}", plan.destination.display());
    if !args.iter().any(|arg| arg == "--apply") {
        println!(
            "dry-run: commit this Igris evolution and pass --apply to export an ordered patch series"
        );
        return Ok(());
    }

    let series = igris_evolution::export(&plan)?;
    println!(
        "exported {} patches to {}",
        series.patches.len(),
        plan.destination.display()
    );
    println!(
        "commit and sync this directory through the private Igris sync repository to share it with other machines"
    );
    Ok(())
}

pub(super) fn prepare(args: &[String]) -> Result<(), String> {
    let source = required_path(args, "--source")?;
    let sync_root = required_path(args, "--sync-root")?;
    let patch_set = required_path(args, "--set")?;
    let upstream = option_value(args, "--upstream")
        .ok_or_else(|| "evolve prepare requires --upstream REVISION".to_owned())?;
    let candidate = required_path(args, "--candidate")?;
    let plan =
        igris_evolution::plan_candidate(&source, &sync_root, &patch_set, &upstream, &candidate)?;
    println!("upstream commit: {}", plan.upstream_commit);
    println!("patch set:      {}", plan.patch_set.display());
    println!("patches:        {}", plan.series.patches.len());
    println!("candidate:      {}", plan.candidate.display());
    if !args.iter().any(|arg| arg == "--apply") {
        println!(
            "dry-run: pass --apply to create the isolated worktree and replay the patch series"
        );
        return Ok(());
    }

    let binary =
        igris_evolution::prepare_candidate(&plan, args.iter().any(|arg| arg == "--build"))?;
    println!("candidate prepared: {}", plan.candidate.display());
    if args.iter().any(|arg| arg == "--build") {
        println!("verified binary candidate: {}", binary.display());
    }
    println!("the active Igris installation was not changed");
    Ok(())
}

pub(super) fn continue_candidate(args: &[String]) -> Result<(), String> {
    let candidate = required_path(args, "--candidate")?;
    let binary =
        igris_evolution::continue_candidate(&candidate, args.iter().any(|arg| arg == "--build"))?;
    println!("patch application continued in {}", candidate.display());
    if args.iter().any(|arg| arg == "--build") {
        println!("verified binary candidate: {}", binary.display());
    }
    Ok(())
}

pub(super) fn build(args: &[String]) -> Result<(), String> {
    let candidate = required_path(args, "--candidate")?;
    let binary = igris_evolution::build_candidate(&candidate)?;
    println!("candidate build succeeded: {}", binary.display());
    println!("the active Igris installation was not changed");
    Ok(())
}

pub(super) fn skip(args: &[String]) -> Result<(), String> {
    let candidate = required_path(args, "--candidate")?;
    igris_evolution::skip_candidate_patch(&candidate)?;
    println!("skipped the conflicted patch in {}", candidate.display());
    Ok(())
}

pub(super) fn abort(args: &[String]) -> Result<(), String> {
    let candidate = required_path(args, "--candidate")?;
    igris_evolution::abort_candidate_patch(&candidate)?;
    println!("aborted patch application in {}", candidate.display());
    println!(
        "the candidate worktree was kept for inspection; the active Igris installation was not changed"
    );
    Ok(())
}

fn required_path(args: &[String], option: &str) -> Result<PathBuf, String> {
    option_value(args, option)
        .map(PathBuf::from)
        .ok_or_else(|| format!("missing required option {option} PATH"))
}
