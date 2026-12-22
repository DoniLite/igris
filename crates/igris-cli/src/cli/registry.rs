use igris_core::application::registry as registry_app;

use super::parse_path;

pub(super) fn init(args: &[String]) -> Result<(), String> {
    let apply = args.iter().any(|arg| arg == "--apply");
    let path = parse_path(args)?;
    if !apply {
        println!("dry-run: would create {}", path.display());
        print!("{}", registry_app::init_template());
        println!("pass --apply to create the file");
        return Ok(());
    }
    registry_app::create(&path)?;
    println!("created {}", path.display());
    Ok(())
}

pub(super) fn validate(args: &[String]) -> Result<(), String> {
    let path = parse_path(args)?;
    let registry = registry_app::load(&path)?;
    println!("registry valid: {}", path.display());
    println!("machine: {} ({})", registry.machine.id, registry.machine.os);
    Ok(())
}
