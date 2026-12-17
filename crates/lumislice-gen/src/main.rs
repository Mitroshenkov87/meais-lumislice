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

    for (name, value) in [
        ("HF_HUB_OFFLINE", "1"),
        ("HF_HUB_DISABLE_TELEMETRY", "1"),
        ("HF_HUB_DISABLE_PROGRESS_BARS", "1"),
    ] {
        unsafe { std::env::set_var(name, value) };
    }
    for name in ["HF_TOKEN", "HUGGING_FACE_HUB_TOKEN", "HUGGINGFACE_TOKEN"] {
        unsafe { std::env::remove_var(name) };
    }

    #[cfg(feature = "lux3d")]
    let status = lumislice_gen::real::run_stdio();
    #[cfg(all(not(feature = "lux3d"), feature = "mock"))]
    let status = lumislice_gen::mock::run_stdio();
    #[cfg(not(any(feature = "lux3d", feature = "mock")))]
    let status = {
        eprintln!("lumislice-gen was built without a backend");
        2
    };
    ExitCode::from(status as u8)
}
