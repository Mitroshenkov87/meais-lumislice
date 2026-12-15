fn main() {
    #[cfg(feature = "mock")]
    if std::env::args_os().len() == 2
        && std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--stdio"))
    {
        std::process::exit(lumislice_gen::mock::run_stdio());
    }
    std::process::exit(2);
}
