use std::process::ExitCode;

// No arguments: serve HTTP. With a command name (`migrate --force`): run that console command.
fn main() -> ExitCode {
    app::configure().run()
}
