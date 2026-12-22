use std::env;
use std::process::ExitCode;

fn main() -> ExitCode {
    igris::cli::run(env::args().skip(1).collect())
}
