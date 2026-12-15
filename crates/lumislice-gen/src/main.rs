fn main() {
    if std::env::args().len() != 2 || std::env::args().nth(1).as_deref() != Some("--stdio") {
        eprintln!("usage: lumislice-gen --stdio");
        std::process::exit(4);
    }

    for (name, value) in [
        ("HF_HUB_OFFLINE", "1"),
        ("HF_HUB_DISABLE_TELEMETRY", "1"),
        ("HF_HUB_DISABLE_PROGRESS_BARS", "1"),
    ] {
        unsafe { std::env::set_var(name, value) };
    }
    for name in ["HF_TOKEN", "HUGGING_FACE_HUB_TOKEN"] {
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
    std::process::exit(status);
}
