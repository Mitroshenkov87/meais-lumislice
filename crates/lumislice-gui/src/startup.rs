use std::ffi::OsString;
use std::path::PathBuf;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AgentOptions {
    pub endpoint: Option<Option<PathBuf>>,
    pub read_only: bool,
}

pub fn agent_options(args: impl IntoIterator<Item = OsString>) -> Result<AgentOptions, String> {
    let mut options = AgentOptions::default();
    let mut args = args.into_iter();
    while let Some(argument) = args.next() {
        if argument == "--agent-read-only" {
            options.read_only = true;
        } else if argument == "--agent-ipc" {
            let endpoint = args
                .next()
                .filter(|value| !value.to_string_lossy().starts_with('-'));
            options.endpoint = Some(endpoint.map(PathBuf::from));
        } else if let Some(path) = argument
            .to_str()
            .and_then(|value| value.strip_prefix("--agent-ipc="))
        {
            if path.is_empty() {
                return Err(
                    "--agent-ipc requires a socket path or no value for the default".into(),
                );
            }
            options.endpoint = Some(Some(PathBuf::from(path)));
        }
    }
    if options.read_only && options.endpoint.is_none() {
        return Err("--agent-read-only requires --agent-ipc".into());
    }
    Ok(options)
}

pub fn initial_model(
    args: impl IntoIterator<Item = OsString>,
    environment: Option<OsString>,
) -> Result<Option<PathBuf>, String> {
    let command_line = parse_args(args)?;
    Ok(command_line.or_else(|| {
        environment
            .filter(|path| !path.is_empty())
            .map(PathBuf::from)
    }))
}

fn parse_args(args: impl IntoIterator<Item = OsString>) -> Result<Option<PathBuf>, String> {
    let mut args = args.into_iter();
    let mut initial_model = None;
    while let Some(argument) = args.next() {
        if argument == "--open" {
            let path = args
                .next()
                .ok_or_else(|| "--open requires a model path".to_owned())?;
            set_open_path(&mut initial_model, path)?;
        } else if let Some(path) = argument
            .to_str()
            .and_then(|argument| argument.strip_prefix("--open="))
        {
            set_open_path(&mut initial_model, OsString::from(path))?;
        } else if argument == "--agent-read-only" {
        } else if argument == "--agent-ipc" {
            let _ = args
                .next()
                .filter(|value| !value.to_string_lossy().starts_with('-'));
        } else if argument.to_string_lossy().starts_with("--agent-ipc=") {
        } else if argument.to_string_lossy().starts_with('-') {
            return Err(format!("unknown option: {}", argument.to_string_lossy()));
        } else if initial_model.is_some() {
            return Err(format!(
                "unexpected extra model path: {}",
                argument.to_string_lossy()
            ));
        } else {
            initial_model = Some(PathBuf::from(argument));
        }
    }
    Ok(initial_model)
}

fn set_open_path(target: &mut Option<PathBuf>, path: OsString) -> Result<(), String> {
    if path.is_empty() {
        return Err("--open requires a non-empty model path".into());
    }
    if target.is_some() {
        return Err("specify only one startup model".into());
    }
    *target = Some(PathBuf::from(path));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    #[test]
    fn open_flag_loads_path_and_takes_precedence_over_environment() {
        let path = initial_model(
            args(&["--open", "assets/cube.stl"]),
            Some(OsString::from("other.stl")),
        )
        .unwrap();
        assert_eq!(path, Some(PathBuf::from("assets/cube.stl")));

        let equals = initial_model(args(&["--open=model with spaces.stl"]), None).unwrap();
        assert_eq!(equals, Some(PathBuf::from("model with spaces.stl")));
    }

    #[test]
    fn environment_loads_path_when_flag_is_absent() {
        let path =
            initial_model(std::iter::empty(), Some(OsString::from("assets/cube.stl"))).unwrap();
        assert_eq!(path, Some(PathBuf::from("assets/cube.stl")));
        assert_eq!(initial_model(std::iter::empty(), None).unwrap(), None);
        assert_eq!(
            initial_model(std::iter::empty(), Some(OsString::new())).unwrap(),
            None
        );
    }

    #[test]
    fn positional_path_remains_supported() {
        let path = initial_model(args(&["assets/cube.stl"]), None).unwrap();
        assert_eq!(path, Some(PathBuf::from("assets/cube.stl")));
    }

    #[test]
    fn invalid_startup_arguments_are_rejected() {
        assert!(initial_model(args(&["--open"]), None).is_err());
        assert!(initial_model(args(&["--open="]), None).is_err());
        assert!(initial_model(args(&["--unknown"]), None).is_err());
        assert!(initial_model(args(&["--open", "a.stl", "b.stl"]), None).is_err());
        assert!(initial_model(args(&["a.stl", "b.stl"]), None).is_err());
    }
}
