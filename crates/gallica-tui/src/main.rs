use std::process::ExitCode;

fn main() -> ExitCode {
    // The language of the system, until the settings or `--lang` name one.
    gallica_core::lang::set(gallica_core::lang::system());
    gallica_tui::main_with(std::env::args_os())
}
