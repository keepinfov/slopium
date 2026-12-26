use super::*;

#[test]
fn check_exposes_read_only_json_without_changing_normal_defaults() {
    let cli = Cli::try_parse_from([
        "slopium",
        "check",
        "--read-only",
        "--diagnostic-format",
        "json",
    ])
    .unwrap();
    let Commands::Check(args) = cli.command else {
        panic!("expected check");
    };
    assert!(args.read_only);
    assert_eq!(args.diagnostic_format, "json");
    let cli = Cli::try_parse_from(["slopium", "check"]).unwrap();
    let Commands::Check(args) = cli.command else {
        panic!("expected check");
    };
    assert!(!args.read_only);
    assert_eq!(args.diagnostic_format, "human");
    assert!(Cli::try_parse_from(["slopium", "check", "--diagnostic-format", "invalid"]).is_err());
}

#[test]
fn read_only_check_resolves_bundled_dependencies_without_creating_a_lock() {
    let root = std::env::temp_dir().join(format!("slopium-read-only-check-{}", std::process::id()));
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/main.slp"), "(fn main () -> i32 0)").unwrap();
    let manifest="[package]\nname='read-only-check'\nversion='0.1.0'\nsource='src'\nentry='src/main.slp'\n[dependencies]\nstd={toolchain=true}\n";
    fs::write(root.join("Slopium.toml"), manifest).unwrap();
    let session =
        Session::open_read_only(Some(root.join("Slopium.toml")), ResolveArgs::default()).unwrap();
    assert!(!root.join(LOCK_FILE).exists());
    assert_eq!(
        fs::read_to_string(root.join("Slopium.toml")).unwrap(),
        manifest
    );
    assert!(session
        .resolution
        .packages
        .values()
        .any(|package| package.id.name == "std"));
    assert!(Session::open_read_only(
        Some(root.join("Slopium.toml")),
        ResolveArgs {
            locked: true,
            ..ResolveArgs::default()
        }
    )
    .is_err());
    assert!(!root.join(LOCK_FILE).exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn generated_completions_include_editor_check_flags() {
    for shell in [
        Shell::Bash,
        Shell::Fish,
        Shell::Zsh,
        Shell::Elvish,
        Shell::PowerShell,
    ] {
        let mut bytes = Vec::new();
        generate(shell, &mut Cli::command(), "slopium", &mut bytes);
        let text = String::from_utf8(bytes).unwrap();
        // Fish's `complete -l` stores long names without their `--` prefix.
        let prefix = if shell == Shell::Fish { "-l " } else { "--" };
        assert!(text.contains(&format!("{prefix}read-only")), "{shell:?}");
        assert!(
            text.contains(&format!("{prefix}diagnostic-format")),
            "{shell:?}"
        );
    }
}
