#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Place {
    Repo,
    Home,
    #[default]
    Folder,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Claude,
    Agent([char; 2]),
    Command,
    Place(Place),
}

const AGENTS: [(&str, [char; 2]); 8] = [
    ("codex", ['C', 'x']),
    ("gemini", ['G', 'e']),
    ("aider", ['A', 'i']),
    ("opencode", ['O', 'c']),
    ("cursor", ['C', 'u']),
    ("cursor-agent", ['C', 'u']),
    ("agy", ['A', 'g']),
    ("antigravity", ['A', 'g']),
];

// A quoted span, not the first token: the prompt quotes a program name that
// holds a space, and splitting one would name a different file.
fn program(command: &str) -> &str {
    let command = command.trim_start();
    let quote = command.chars().next().filter(|c| *c == '"' || *c == '\'');
    match quote {
        Some(q) => {
            let rest = &command[q.len_utf8()..];
            rest.split_once(q).map_or(rest, |(inside, _)| inside)
        }
        None => command.split_whitespace().next().unwrap_or(""),
    }
}

pub fn command_name(command: &str) -> &str {
    let token = program(command);
    let base = token.rsplit(['\\', '/']).next().unwrap_or(token);
    match base.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem,
        _ => base,
    }
}

pub fn pick(command: Option<&str>, place: Place) -> Icon {
    let Some(name) = command.map(command_name).filter(|n| !n.is_empty()) else {
        return Icon::Place(place);
    };
    if name.eq_ignore_ascii_case("claude") {
        return Icon::Claude;
    }
    match AGENTS
        .iter()
        .find(|(known, _)| name.eq_ignore_ascii_case(known))
    {
        Some((_, monogram)) => Icon::Agent(*monogram),
        None => Icon::Command,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_is_its_first_token_without_a_path_or_an_extension() {
        assert_eq!(command_name("claude"), "claude");
        assert_eq!(command_name("cargo test -j 4"), "cargo");
        assert_eq!(command_name("  npm   run build"), "npm");
        assert_eq!(command_name(r"C:\tools\CLAUDE.EXE"), "CLAUDE");
        assert_eq!(command_name(r".\codex.exe --help"), "codex");
        assert_eq!(command_name("/usr/bin/git status"), "git");
        assert_eq!(command_name("'claude'"), "claude");
        assert_eq!(command_name("my.app.exe"), "my.app");
        assert_eq!(command_name(".gitignore"), ".gitignore");
        assert_eq!(command_name(""), "");
        assert_eq!(command_name("   "), "");
        assert_eq!(command_name("\t\n claude"), "claude");
    }

    #[test]
    fn a_quoted_program_is_not_cut_at_its_space() {
        assert_eq!(command_name(r#""C:\my tools\x.exe" -q"#), "x");
        assert_eq!(
            command_name(r#""C:\Program Files\nodejs\claude.exe""#),
            "claude"
        );
        assert_eq!(command_name(r"'C:\Program Files\x\agy.exe' chat"), "agy");
        assert_eq!(
            command_name(r#""C:\unterminated\codex.exe"#),
            "codex",
            "a quote nothing closes still names the program"
        );
        assert_eq!(command_name(r#""""#), "");
        assert_eq!(
            pick(
                Some(r#""C:\Program Files\nodejs\claude.exe""#),
                Place::Folder
            ),
            Icon::Claude
        );
    }

    #[test]
    fn claude_outranks_every_other_rule() {
        for place in [Place::Repo, Place::Home, Place::Folder] {
            assert_eq!(pick(Some("claude"), place), Icon::Claude);
            assert_eq!(pick(Some("claude --resume"), place), Icon::Claude);
            assert_eq!(pick(Some(r"C:\bin\Claude.exe"), place), Icon::Claude);
        }
    }

    #[test]
    fn a_known_agent_gets_its_monogram_and_anything_else_the_command_icon() {
        assert_eq!(pick(Some("codex"), Place::Repo), Icon::Agent(['C', 'x']));
        assert_eq!(
            pick(Some("gemini chat"), Place::Repo),
            Icon::Agent(['G', 'e'])
        );
        assert_eq!(pick(Some("AIDER"), Place::Repo), Icon::Agent(['A', 'i']));
        assert_eq!(
            pick(Some("cursor-agent"), Place::Repo),
            Icon::Agent(['C', 'u'])
        );
        for other in ["cargo build", "npm", "ping 1.1.1.1", "claudette", "code"] {
            assert_eq!(pick(Some(other), Place::Repo), Icon::Command, "{other}");
        }
    }

    #[test]
    fn with_no_command_the_place_decides_and_a_blank_one_is_no_command() {
        for place in [Place::Repo, Place::Home, Place::Folder] {
            assert_eq!(pick(None, place), Icon::Place(place));
            assert_eq!(pick(Some(""), place), Icon::Place(place));
            assert_eq!(pick(Some("   "), place), Icon::Place(place));
        }
        assert_eq!(Place::default(), Place::Folder);
    }

    #[test]
    fn every_monogram_is_two_printable_letters() {
        for (name, monogram) in AGENTS {
            assert!(!name.is_empty());
            assert_eq!(name, name.to_ascii_lowercase(), "{name} is matched folded");
            assert!(
                monogram.iter().all(char::is_ascii_alphanumeric),
                "{name}: {monogram:?}"
            );
        }
    }
}
