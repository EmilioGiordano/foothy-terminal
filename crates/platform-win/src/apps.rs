#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum App {
    Claude,
    Antigravity,
    OpenCode,
    Cursor,
    Codex,
    Gemini,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Place {
    Repo,
    Home,
    #[default]
    Folder,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Cli(App),
    Shell(Place),
}

impl App {
    pub fn from_exe(exe: &str) -> Option<Self> {
        let name = exe
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or(exe)
            .to_ascii_lowercase();
        Some(match name.as_str() {
            "claude.exe" | "claude" => Self::Claude,
            "agy.exe" | "agy" | "antigravity.exe" | "antigravity" => Self::Antigravity,
            "opencode.exe" | "opencode" => Self::OpenCode,
            "cursor.exe" | "cursor" | "cursor-agent.exe" | "cursor-agent" => Self::Cursor,
            "codex.exe" | "codex" => Self::Codex,
            "gemini.exe" | "gemini" => Self::Gemini,
            _ => return None,
        })
    }

    pub fn pick(descendants: &[(usize, String)]) -> Option<Self> {
        descendants
            .iter()
            .filter_map(|(depth, exe)| Self::from_exe(exe).map(|app| (*depth, app)))
            .max_by_key(|(depth, _)| *depth)
            .map(|(_, app)| app)
    }
}

impl Icon {
    pub fn label(self) -> &'static str {
        match self {
            Self::Cli(App::Claude) => "Claude",
            Self::Cli(App::Antigravity) => "Antigravity",
            Self::Cli(App::OpenCode) => "OpenCode",
            Self::Cli(App::Cursor) => "Cursor",
            Self::Cli(App::Codex) => "Codex",
            Self::Cli(App::Gemini) => "Gemini",
            Self::Shell(Place::Repo) => "Git repository",
            Self::Shell(Place::Home) => "Home directory",
            Self::Shell(Place::Folder) => "Shell",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[(usize, &str)]) -> Vec<(usize, String)> {
        list.iter().map(|(d, n)| (*d, n.to_string())).collect()
    }

    #[test]
    fn known_clis_are_recognised_by_executable_name() {
        for (exe, app) in [
            ("claude.exe", App::Claude),
            (r"C:\tools\AGY.EXE", App::Antigravity),
            ("antigravity.exe", App::Antigravity),
            ("opencode.exe", App::OpenCode),
            ("cursor-agent.exe", App::Cursor),
            ("codex.exe", App::Codex),
            ("gemini.exe", App::Gemini),
        ] {
            assert_eq!(App::from_exe(exe), Some(app), "{exe}");
        }
        assert_eq!(App::from_exe("powershell.exe"), None);
        assert_eq!(App::from_exe("node.exe"), None);
    }

    #[test]
    fn the_deepest_known_descendant_wins_over_the_shell_and_its_tools() {
        let tree = names(&[(1, "claude.exe"), (2, "git.exe"), (2, "node.exe")]);
        assert_eq!(App::pick(&tree), Some(App::Claude));
        let nested = names(&[(1, "node.exe"), (2, "opencode.exe")]);
        assert_eq!(App::pick(&nested), Some(App::OpenCode));
    }

    #[test]
    fn a_plain_shell_without_a_known_cli_is_recognised_as_no_cli_at_all() {
        assert_eq!(App::pick(&names(&[(1, "git.exe")])), None);
        assert_eq!(App::pick(&[]), None);
    }
    #[test]
    fn every_icon_has_its_own_ascii_label() {
        let icons = [
            Icon::Cli(App::Claude),
            Icon::Cli(App::Antigravity),
            Icon::Cli(App::OpenCode),
            Icon::Cli(App::Cursor),
            Icon::Cli(App::Codex),
            Icon::Cli(App::Gemini),
            Icon::Shell(Place::Repo),
            Icon::Shell(Place::Home),
            Icon::Shell(Place::Folder),
        ];
        let mut labels: Vec<&str> = icons.iter().map(|i| i.label()).collect();
        assert!(labels.iter().all(|l| l.is_ascii()), "{labels:?}");
        labels.sort_unstable();
        labels.dedup();
        assert_eq!(labels.len(), icons.len());
    }
}
