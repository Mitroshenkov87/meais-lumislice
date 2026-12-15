use std::process::ExitCode;

fn main() -> ExitCode {
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    if arguments.len() == 1 && arguments[0] == "--help" {
        println!("Usage: lumislice-gen --stdio");
        return ExitCode::SUCCESS;
    }
    if arguments.len() != 1 || arguments[0] != "--stdio" {
        eprintln!("Usage: lumislice-gen --stdio");
        return ExitCode::from(4);
    }

    #[cfg(feature = "mock")]
    {
        ExitCode::from(lumislice_gen::mock::run_stdio() as u8)
    }
    #[cfg(not(feature = "mock"))]
    {
        eprintln!("no generation backend was compiled in");
        ExitCode::from(2)
    }
}
