//! What the command line asks for. Kept apart from `main` so it is tested.

use std::path::PathBuf;

pub const USAGE: &str = "usage: nexus [serve]\n\n  (no argument)   open the Nexus control panel\n  serve           run the Nexus MCP server on this computer (127.0.0.1) until stopped";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// `nexus serve`: the server, no window.
    Serve,
    /// `nexus`: the control panel.
    Panel(PanelOptions),
    Help,
    /// Not understood; the text says why.
    Usage(String),
}

/// Options that only exist in a `demo` build.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PanelOptions {
    /// Use an in-memory keychain and a pretend sign-in. Needs `NEXUS_CONFIG_DIR`.
    pub demo: bool,
    /// Save a picture of every screen into this folder, then quit.
    pub tour: Option<PathBuf>,
    /// Draw at this percentage of the normal size (200 is a HiDPI display), to check layout.
    pub scale_percent: Option<u32>,
}

pub fn parse(args: &[String]) -> Command {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        [] => Command::Panel(PanelOptions::default()),
        ["serve"] => Command::Serve,
        ["--help" | "-h" | "help"] => Command::Help,
        rest => parse_panel_flags(rest),
    }
}

fn parse_panel_flags(args: &[&str]) -> Command {
    let mut options = PanelOptions::default();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match *arg {
            "--demo" if cfg!(feature = "demo") => options.demo = true,
            "--tour" if cfg!(feature = "demo") => match iter.next() {
                Some(dir) => options.tour = Some(PathBuf::from(dir)),
                None => return Command::Usage("--tour needs a folder".to_string()),
            },
            "--scale" if cfg!(feature = "demo") => {
                match iter.next().and_then(|n| n.parse::<u32>().ok()) {
                    Some(percent) if (50..=400).contains(&percent) => {
                        options.scale_percent = Some(percent)
                    }
                    _ => {
                        return Command::Usage(
                            "--scale needs a percentage from 50 to 400".to_string(),
                        );
                    }
                }
            }
            other => return Command::Usage(format!("unknown argument: {other}")),
        }
    }
    Command::Panel(options)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn no_arguments_opens_the_panel_and_serve_serves() {
        assert_eq!(parse(&args(&[])), Command::Panel(PanelOptions::default()));
        assert_eq!(parse(&args(&["serve"])), Command::Serve);
        assert_eq!(parse(&args(&["--help"])), Command::Help);
    }

    #[test]
    fn anything_else_is_a_usage_error() {
        assert!(matches!(parse(&args(&["bogus"])), Command::Usage(_)));
        assert!(matches!(parse(&args(&["serve", "now"])), Command::Usage(_)));
    }

    #[cfg(not(feature = "demo"))]
    #[test]
    fn the_demo_options_do_not_exist_in_a_normal_build() {
        for flag in [
            &["--demo"][..],
            &["--tour", "out"],
            &["--scale", "200"],
            &["--demo", "--scale", "200"],
        ] {
            assert!(
                matches!(parse(&args(flag)), Command::Usage(_)),
                "{flag:?} must be refused"
            );
        }
    }

    #[cfg(feature = "demo")]
    #[test]
    fn the_demo_options_parse_in_a_demo_build() {
        let Command::Panel(options) = parse(&args(&["--demo", "--scale", "200", "--tour", "out"]))
        else {
            panic!("not a panel")
        };
        assert!(options.demo);
        assert_eq!(options.scale_percent, Some(200));
        assert_eq!(options.tour.as_deref(), Some(std::path::Path::new("out")));
        assert!(matches!(parse(&args(&["--scale", "9"])), Command::Usage(_)));
        assert!(matches!(parse(&args(&["--tour"])), Command::Usage(_)));
    }
}
