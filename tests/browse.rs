use environment_variable_manager::{Application, RegistryReader, Scope, Variable};
use std::path::PathBuf;

struct Fixture;
impl RegistryReader for Fixture {
    fn read_scope(&self, scope: Scope) -> Result<Vec<Variable>, String> {
        Ok(vec![Variable::text(
            scope,
            "Path",
            " a;;b,b;%SystemRoot%; a;",
            false,
        )])
    }
}
fn unreserved_path(label: &str) -> PathBuf {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let path = std::env::temp_dir().join(format!(
        "evm-test-{label}-{}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    eprintln!(
        "[fixture-owner] test={:?}; path={}",
        std::thread::current().name(),
        path.display()
    );
    assert!(
        !path.exists(),
        "Never reuse a pre-existing test location: {}",
        path.display()
    );
    path
}
fn directory(label: &str) -> PathBuf {
    let path = unreserved_path(label);
    std::fs::create_dir(&path).expect("Exclusively reserve owned test directory");
    path
}
#[test]
fn browse_keeps_user_and_system_variables_distinct() {
    let path = directory("browse");
    let app = Application::open(&Fixture, &path);
    let variables = app.browse("", None);
    assert_eq!(
        variables
            .iter()
            .map(|v| (v.scope, v.name.as_str()))
            .collect::<Vec<_>>(),
        vec![(Scope::User, "Path"), (Scope::System, "Path")]
    );
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn selection_preserves_exact_entries_and_searches_name_or_raw_value() {
    let path = directory("entries");
    let app = Application::open(&Fixture, &path);
    let selected = app
        .select(Scope::User, "pAtH")
        .expect("case-insensitive identity");
    assert_eq!(
        selected.entries().unwrap(),
        vec![" a", "", "b,b", "%SystemRoot%", " a", ""]
    );
    assert_eq!(app.browse("systemroot", Some(Scope::System)).len(), 1);
    assert_eq!(app.browse("missing", None).len(), 0);
    std::fs::remove_dir_all(path).unwrap();
}

struct Unreadable;
impl RegistryReader for Unreadable {
    fn read_scope(&self, scope: Scope) -> Result<Vec<Variable>, String> {
        match scope {
            Scope::User => Ok(vec![]),
            Scope::System => Err("Access denied (5)".into()),
        }
    }
}
#[test]
fn unreadable_scope_is_not_an_empty_scope() {
    let path = directory("unreadable");
    let app = Application::open(&Unreadable, &path);
    assert_eq!(app.scope_error(Scope::User), None);
    assert_eq!(app.scope_error(Scope::System), Some("Access denied (5)"));
    std::fs::remove_dir_all(path).unwrap();
}

struct Empty;
impl RegistryReader for Empty {
    fn read_scope(&self, _: Scope) -> Result<Vec<Variable>, String> {
        Ok(vec![])
    }
}
#[test]
fn first_launch_persists_baseline_and_reopen_records_gap_before_advancing_it() {
    let path = unreserved_path("baseline");
    let first = Application::open(&Fixture, &path);
    assert_eq!(first.storage_error(), None);
    assert_eq!(first.baseline().unwrap().len(), 2);
    drop(first);
    let reopened = Application::open(&Empty, &path);
    assert!(reopened.browse("", None).is_empty());
    assert_eq!(
        reopened.history(None, 0, 10).unwrap()[0]
            .before
            .as_ref()
            .unwrap()
            .entries()
            .unwrap(),
        vec![" a", "", "b,b", "%SystemRoot%", " a", ""]
    );
    assert!(reopened.baseline().unwrap().is_empty());
    assert_eq!(reopened.history(None, 0, 10).unwrap().len(), 2);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn corrupt_existing_database_preserves_bytes_and_leaves_browsing_available() {
    let path = directory("corrupt");
    std::fs::create_dir_all(&path).unwrap();
    let database = path.join("environment.sqlite");
    std::fs::write(&database, b"preserve this existing data").unwrap();
    let app = Application::open(&Fixture, &path);
    assert!(app.storage_error().is_some());
    assert_eq!(app.browse("", None).len(), 2);
    assert_eq!(
        std::fs::read(&database).unwrap(),
        b"preserve this existing data"
    );
    std::fs::remove_dir_all(path).unwrap();
}
#[test]
fn read_failure_never_initializes_an_incomplete_baseline() {
    let path = directory("no-baseline");
    let unreadable = Application::open(&Unreadable, &path);
    assert!(unreadable.baseline().is_none());
    drop(unreadable);
    let recovered = Application::open(&Fixture, &path);
    assert_eq!(recovered.baseline().unwrap().len(), 2);
    std::fs::remove_dir_all(path).unwrap();
}
#[test]
fn unavailable_data_directory_does_not_hide_current_variables() {
    let path = unreserved_path("file-instead-of-directory");
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .unwrap();
    file.write_all(b"keep").unwrap();
    drop(file);
    let app = Application::open(&Fixture, &path);
    assert!(app.storage_error().is_some());
    assert_eq!(app.browse("", None).len(), 2);
    assert_eq!(std::fs::read(&path).unwrap(), b"keep");
    std::fs::remove_file(path).unwrap();
}

#[test]
fn unnamed_registry_value_is_read_only_without_losing_its_empty_text() {
    struct Unnamed;
    impl RegistryReader for Unnamed {
        fn read_scope(&self, scope: Scope) -> Result<Vec<Variable>, String> {
            Ok(vec![Variable::text(scope, "", "", false)])
        }
    }
    let path = directory("unnamed");
    let app = Application::open(&Unnamed, &path);
    let value = app.select(Scope::User, "").unwrap();
    assert!(
        value.read_only(),
        "An unnamed registry value is not an editable environment-variable name"
    );
    assert_eq!(value.entries().unwrap(), vec![""]);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn preview_leaves_path_and_multi_entry_references_literal() {
    use environment_variable_manager::entry_expansion::Builtins;

    let path = directory("preview-literal-lists");
    let oversized_list = format!("{};%MISSING%", "x".repeat(600_000));
    let mut malformed_list = Variable::text(Scope::User, "MALFORMED", "x;", false);
    malformed_list.bytes.extend_from_slice(&[0, 0]);
    let app = Application::open(
        &PreviewSnapshot(
            vec![
                Variable::text(Scope::System, "PATH", r"C:\Single", false),
                Variable::text(Scope::User, "LIST", &oversized_list, true),
                Variable::text(Scope::User, "TRAILING", "first;", false),
                Variable::text(Scope::User, "ALIAS", "%LIST%", true),
                malformed_list,
            ],
            None,
        ),
        &path,
    );
    let builtins = Builtins::new(Some(r"C:\Windows".into()), None);
    let preview = app.expanded_entry(
        Scope::User,
        r"pre%pAtH%\bin %ALIAS% %LIST% %TRAILING% %SystemRoot%",
        &builtins,
    );
    assert_eq!(
        preview.text,
        r"pre%pAtH%\bin %LIST% %LIST% %TRAILING% C:\Windows"
    );
    assert!(!preview.incomplete && !preview.limit_reached);

    let invalid = app.expanded_entry(Scope::User, "%MALFORMED%", &builtins);
    assert_eq!(invalid.text, "%MALFORMED%");
    assert!(invalid.incomplete && !invalid.limit_reached);

    let missing_path =
        Application::open(&Empty, &path).expanded_entry(Scope::System, "%PATH%", &builtins);
    assert_eq!(missing_path.text, "%PATH%");
    assert!(!missing_path.incomplete);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn builtins_read_windows_paths_for_the_current_user() {
    use environment_variable_manager::entry_expansion::Builtins;
    use std::path::Path;

    let path = directory("preview-windows-paths");
    let app = Application::open(&Empty, &path);
    let builtins = Builtins::windows();
    let windows = app.expanded_entry(Scope::System, r"%SystemRoot%\System32", &builtins);
    assert!(!windows.incomplete, "{windows:?}");
    assert!(Path::new(&windows.text).is_absolute());
    assert!(Path::new(&windows.text).is_dir());

    let profile = app.expanded_entry(Scope::User, "%USERPROFILE%", &builtins);
    assert!(!profile.incomplete, "{profile:?}");
    assert!(Path::new(&profile.text).is_absolute());
    assert!(Path::new(&profile.text).is_dir());
    assert_eq!(
        app.expanded_entry(Scope::System, "%userprofile%", &builtins),
        profile
    );
    assert!(app.browse("", None).is_empty());
    std::fs::remove_dir_all(path).unwrap();
}

struct PreviewSnapshot(Vec<Variable>, Option<Scope>);

impl RegistryReader for PreviewSnapshot {
    fn read_scope(&self, scope: Scope) -> Result<Vec<Variable>, String> {
        if self.1 == Some(scope) {
            return Err("Unavailable scope".into());
        }
        Ok(self
            .0
            .iter()
            .filter(|value| value.scope == scope)
            .cloned()
            .collect())
    }
}

#[test]
fn preview_uses_saved_precedence_and_preserves_literal_text() {
    use environment_variable_manager::entry_expansion::Builtins;

    let path = directory("preview-saved-precedence");
    let app = Application::open(
        &PreviewSnapshot(
            vec![
                Variable::text(Scope::System, "JAVA_HOME", r"D:\java", false),
                Variable::text(Scope::User, "java_home", r"\\host\share;a", true),
                Variable::text(Scope::System, "NESTED", r"%JAVA_HOME%\%UserProfile%", true),
                Variable::text(Scope::User, "SystemRoot", "", false),
            ],
            None,
        ),
        &path,
    );
    let builtins = Builtins::new(
        Some(r"C:\Windows".into()),
        Some(r"D:\Profiles\A%Li%".into()),
    );
    let raw = " a 雪,\r\n%%NESTED%%systemroot% %JAVA_HOME% final%";
    let user = app.expanded_entry(Scope::User, raw, &builtins);
    assert_eq!(
        user.text,
        " a 雪,\r\n%%JAVA_HOME%\\D:\\Profiles\\A%Li% %JAVA_HOME% final%"
    );
    assert!(!user.incomplete);
    let system = app.expanded_entry(Scope::System, raw, &builtins);
    assert_eq!(
        system.text,
        " a 雪,\r\n%D:\\java\\D:\\Profiles\\A%Li%C:\\Windows D:\\java final%"
    );
    assert!(!system.incomplete);
    let plain = app.expanded_entry(Scope::User, r"  \\host\雪, name  ", &builtins);
    assert_eq!(plain.text, r"  \\host\雪, name  ");
    assert!(!plain.incomplete);
    let literal_percent = app.expanded_entry(Scope::System, "50%= %SystemRoot%", &builtins);
    assert_eq!(literal_percent.text, r"50%= C:\Windows");
    assert!(!literal_percent.incomplete);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn preview_keeps_unresolved_tokens_visible() {
    use environment_variable_manager::entry_expansion::Builtins;

    let path = directory("preview-unresolved");
    let app = Application::open(
        &PreviewSnapshot(
            vec![
                Variable::text(Scope::System, "A", "%B%", true),
                Variable::text(Scope::System, "B", "%a%", false),
                Variable {
                    scope: Scope::System,
                    name: "SystemRoot".into(),
                    registry_type: 3,
                    bytes: vec![1, 2, 3],
                },
            ],
            None,
        ),
        &path,
    );
    let builtins = Builtins::new(Some(r"C:\Windows".into()), None);
    let preview = app.expanded_entry(
        Scope::System,
        "%A%/%SystemRoot%/%USERPROFILE%/%unlisted%/trailing%",
        &builtins,
    );
    assert_eq!(
        preview.text,
        "%a%/%SystemRoot%/%USERPROFILE%/%unlisted%/trailing%"
    );
    assert!(preview.incomplete);
    assert!(!preview.limit_reached);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn selected_preview_keeps_scopes_distinct_and_stops_at_an_owner_cycle() {
    use environment_variable_manager::entry_expansion::Builtins;

    let path = directory("preview-selected-cycle");
    let app = Application::open(
        &PreviewSnapshot(
            vec![
                Variable::text(Scope::System, "CONFIG", "prefix%CONFIG%", true),
                Variable::text(Scope::User, "SELF", "%SeLf%%LARGE%", true),
                Variable::text(Scope::User, "LARGE", &"x".repeat(300_000), false),
                Variable::text(Scope::User, "SINGLE", r"C:\Tools", false),
                Variable::text(Scope::User, "RECURRENT", "prefix%ALIAS%", true),
                Variable::text(Scope::User, "ALIAS", "%RECURRENT%", true),
            ],
            None,
        ),
        &path,
    );
    let builtins = Builtins::default();
    for (name, raw, expected) in [
        ("CONFIG", "%CONFIG%", "prefix%CONFIG%"),
        ("SELF", "%SELF%", "%SELF%"),
        ("RECURRENT", "%ALIAS%", "%RECURRENT%"),
    ] {
        let preview = app.expanded_selected_entry(Scope::User, name, raw, &builtins);
        assert_eq!(preview.text, expected);
        assert!(preview.incomplete && !preview.limit_reached);
    }
    let valid = app.expanded_selected_entry(Scope::User, "SINGLE", "%SINGLE%", &builtins);
    assert_eq!(valid.text, r"C:\Tools");
    assert!(!valid.incomplete);

    let large = app.expanded_selected_entry(Scope::User, "SINGLE", "%LARGE%", &builtins);
    assert_eq!(large.text, "%LARGE%");
    assert!(large.limit_reached);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn preview_does_not_infer_absence_from_an_unreadable_scope() {
    use environment_variable_manager::entry_expansion::Builtins;

    let path = directory("preview-unreadable");
    let mut snapshot = PreviewSnapshot(
        vec![
            Variable::text(Scope::User, "LOCAL", "user", false),
            Variable::text(Scope::System, "LOCAL", "system", false),
        ],
        None,
    );
    let mut app = Application::open(&snapshot, &path);
    let builtins = Builtins::new(Some(r"C:\Windows".into()), None);
    snapshot.1 = Some(Scope::User);
    app.observe(&snapshot);
    let user = app.expanded_entry(Scope::User, "%LOCAL%/%SystemRoot%", &builtins);
    assert_eq!(user.text, "%LOCAL%/%SystemRoot%");
    assert!(user.incomplete);
    let system = app.expanded_entry(Scope::System, "%LOCAL%/%SystemRoot%", &builtins);
    assert_eq!(system.text, r"system/C:\Windows");
    assert!(!system.incomplete);
    snapshot.1 = Some(Scope::System);
    app.observe(&snapshot);
    let user = app.expanded_entry(Scope::User, "%LOCAL%/%SystemRoot%", &builtins);
    assert_eq!(user.text, "user/%SystemRoot%");
    assert!(user.incomplete);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn preview_limits_keep_the_original_entry() {
    use environment_variable_manager::entry_expansion::Builtins;

    let path = directory("preview-limits");
    let long_name = "E".repeat(400);
    let mut values = vec![
        Variable::text(Scope::User, "LARGE", &"x".repeat(300_000), false),
        Variable::text(
            Scope::User,
            "ERASE",
            &format!("%{long_name}%").repeat(1_500),
            true,
        ),
        Variable::text(Scope::User, &long_name, "", false),
    ];
    values.extend((0..100).map(|depth| {
        Variable::text(
            Scope::User,
            &format!("DEPTH{depth}"),
            &format!("%DEPTH{}%", depth + 1),
            true,
        )
    }));
    let app = Application::open(&PreviewSnapshot(values, None), &path);
    let builtins = Builtins::default();
    for raw in ["prefix%LARGE%suffix", "%DEPTH0%", "prefix%ERASE%suffix"] {
        let preview = app.expanded_entry(Scope::User, raw, &builtins);
        assert_eq!(preview.text, raw);
        assert!(preview.incomplete);
        assert!(preview.limit_reached);
    }
    let plain = "x".repeat(300_000);
    let preview = app.expanded_entry(Scope::User, &plain, &builtins);
    assert_eq!(preview.text, plain);
    assert!(!preview.incomplete);
    std::fs::remove_dir_all(path).unwrap();
}
