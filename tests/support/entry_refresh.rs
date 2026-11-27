//! Exercise observation while editing through the real window, in an owned child.
use crate::native_status;
use environment_variable_manager::{
    desktop,
    startup::{RegistrationState, StartupRegistration},
    RegistryReader, RegistryWriter, Scope, Variable,
};
use std::{
    path::PathBuf,
    process::Command,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::*,
    UI::{
        Controls::*,
        Input::KeyboardAndMouse::{IsWindowEnabled, VK_ESCAPE, VK_F2},
        WindowsAndMessaging::*,
    },
};

struct Fixture(Arc<Mutex<String>>);
impl RegistryReader for Fixture {
    fn read_scope(&self, scope: Scope) -> Result<Vec<Variable>, String> {
        Ok(if scope == Scope::User {
            let mut values = vec![Variable::text(
                scope,
                "OwnedFixture",
                &self.0.lock().unwrap(),
                false,
            )];
            values.push(Variable {
                scope,
                name: "RawFixture".into(),
                registry_type: 3,
                bytes: vec![0, 255],
            });
            values
        } else {
            vec![]
        })
    }
}
impl RegistryWriter for Fixture {
    fn write_user(&self, _: &Variable) -> Result<(), String> {
        panic!("This fixture must never write environment variables")
    }
}
#[derive(Default)]
struct Registration(Arc<Mutex<RegistrationState>>);
impl StartupRegistration for Registration {
    fn state(&self) -> Result<RegistrationState, String> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn replace(&self, expected: Option<&str>, desired: Option<&str>) -> Result<(), String> {
        let mut state = self.0.lock().unwrap();
        assert_eq!(state.command.as_deref(), expected);
        state.command = desired.map(str::to_owned);
        Ok(())
    }
}
fn wait(mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    while !condition() {
        assert!(Instant::now() < deadline, "Owned window did not settle");
        std::thread::sleep(Duration::from_millis(10));
    }
}
unsafe fn text(window: HWND) -> String {
    let mut buffer = vec![0; GetWindowTextLengthW(window) as usize + 1];
    let length = GetWindowTextW(window, buffer.as_mut_ptr(), buffer.len() as i32);
    String::from_utf16_lossy(&buffer[..length as usize])
}
unsafe fn select(window: HWND, index: usize) {
    let item = LVITEMW {
        stateMask: LVIS_SELECTED | LVIS_FOCUSED,
        state: LVIS_SELECTED | LVIS_FOCUSED,
        ..Default::default()
    };
    SendMessageW(window, LVM_SETITEMSTATE, index, &item as *const _ as isize);
}

#[test]
fn automatic_observation_preserves_active_entry_and_editor_selection() {
    run_child("entry_refresh::observation_child");
}
#[test]
fn invalid_startup_path_can_be_disabled_through_the_checkbox() {
    run_child("entry_refresh::startup_path_child");
}
fn run_child(test: &str) {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let directory = std::env::temp_dir().join(format!(
        "evm-entry-refresh-{}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::create_dir(&directory).expect("Exclusively reserve owned fixture");
    let log = std::fs::File::create(directory.join("child.log")).unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--ignored", "--nocapture"])
        .env("EVM_ENTRY_REFRESH_FIXTURE", &directory)
        .stdout(log.try_clone().unwrap())
        .stderr(log)
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("Owned fixture timed out; evidence: {}", directory.display());
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(
        status.success(),
        "Native entry regression: {}\n{}",
        directory.display(),
        std::fs::read_to_string(directory.join("child.log")).unwrap()
    );
    let owned = directory.canonicalize().unwrap();
    assert!(owned.starts_with(std::env::temp_dir().canonicalize().unwrap()));
    std::fs::remove_dir_all(owned).unwrap();
}

#[test]
#[ignore = "executed only by the owned native child harness"]
fn startup_path_child() {
    let directory = PathBuf::from(std::env::var_os("EVM_ENTRY_REFRESH_FIXTURE").unwrap());
    let value = Arc::new(Mutex::new("fixture".to_owned()));
    let data = directory.join("data");
    let executable = format!("C:/{}/environment-variable-manager.exe", "a".repeat(220));
    let command = format!("\"{executable}\" --tray");
    drop(environment_variable_manager::Application::open(
        &Fixture(value.clone()),
        &data,
    ));
    rusqlite::Connection::open(data.join("environment.sqlite"))
        .unwrap()
        .execute(
            "INSERT INTO settings(id,startup_enabled,startup_command) VALUES(1,1,?1)",
            [&command],
        )
        .unwrap();
    let state = Arc::new(Mutex::new(RegistrationState {
        command: Some(command),
        blocked: false,
    }));
    let observed = state.clone();
    let controller = std::thread::spawn(move || unsafe {
        let mut window = std::ptr::null_mut();
        wait(|| {
            window =
                native_status::find_owned_window("EnvironmentManager.Main", std::process::id());
            !window.is_null()
                && text(window) == "Environment Manager"
                && IsWindowEnabled(GetDlgItem(window, 152)) != 0
        });
        let result = std::panic::catch_unwind(|| {
            let checkbox = GetDlgItem(window, 152);
            assert_eq!(
                SendMessageW(checkbox, BM_GETCHECK, 0, 0),
                BST_CHECKED as isize
            );
            // An actual click must turn off the saved preference despite the status error.
            SendMessageW(checkbox, BM_CLICK, 0, 0);
            wait(|| observed.lock().unwrap().command.is_none() && IsWindowEnabled(checkbox) != 0);
            assert_eq!(
                SendMessageW(checkbox, BM_GETCHECK, 0, 0),
                BST_UNCHECKED as isize
            );
        });
        SendMessageW(window, WM_COMMAND, 151, 0);
        result
    });
    desktop::run_with_startup(
        Fixture(value),
        data,
        Registration(state),
        PathBuf::from(executable),
        false,
    )
    .unwrap();
    if let Err(error) = controller.join().unwrap() {
        std::panic::resume_unwind(error);
    }
}

#[test]
#[ignore = "executed only by the owned native child harness"]
fn observation_child() {
    let directory = PathBuf::from(std::env::var_os("EVM_ENTRY_REFRESH_FIXTURE").unwrap());
    let value = Arc::new(Mutex::new("first;second;third".to_owned()));
    let external = value.clone();
    let controller = std::thread::spawn(move || unsafe {
        let mut window = std::ptr::null_mut();
        wait(|| {
            window =
                native_status::find_owned_window("EnvironmentManager.Main", std::process::id());
            !window.is_null() && native_status::healthy(window)
        });
        let result = std::panic::catch_unwind(|| {
            let entries = GetDlgItem(window, 104);
            let preview = GetDlgItem(window, 105);
            let mut cell = RECT {
                left: LVIR_BOUNDS as i32,
                top: 1,
                ..Default::default()
            };
            assert_ne!(
                SendMessageW(entries, LVM_GETSUBITEMRECT, 1, &mut cell as *mut _ as isize),
                0
            );
            let point = ((cell.top + cell.bottom) as isize / 2) << 16 | (cell.left + 5) as isize;
            PostMessageW(entries, WM_LBUTTONDOWN, 1, point);
            PostMessageW(entries, WM_LBUTTONUP, 0, point);
            wait(|| text(preview) == "second");
            assert_ne!(
                GetWindowLongPtrW(preview, GWL_STYLE) & ES_READONLY as isize,
                0
            );
            let editor = GetDlgItem(window, 114);
            assert_eq!(IsWindowVisible(editor), 0, "single click only selects");
            PostMessageW(entries, WM_LBUTTONDBLCLK, 1, point);
            PostMessageW(entries, WM_LBUTTONUP, 0, point);
            wait(|| IsWindowVisible(GetDlgItem(window, 114)) != 0);
            let editor = GetDlgItem(window, 114);
            assert_eq!(text(editor), "second");
            let cancelled: Vec<u16> = "cancel this".encode_utf16().chain(Some(0)).collect();
            SendMessageW(editor, EM_REPLACESEL, 1, cancelled.as_ptr() as isize);
            assert_eq!(text(preview), "cancel this");
            PostMessageW(editor, WM_KEYDOWN, VK_ESCAPE as usize, 0);
            wait(|| IsWindowVisible(editor) == 0);
            assert_eq!(text(preview), "second");
            assert_eq!(IsWindowEnabled(GetDlgItem(window, 110)), 0);
            SendMessageW(window, WM_COMMAND, 109, 0);
            SendMessageW(entries, WM_KEYDOWN, VK_F2 as usize, 0);
            assert_eq!(text(editor), "second");
            let draft: Vec<u16> = "second-unsaved".encode_utf16().chain(Some(0)).collect();
            SendMessageW(editor, EM_SETSEL, 0, -1);
            SendMessageW(editor, EM_REPLACESEL, 1, draft.as_ptr() as isize);
            SendMessageW(editor, EM_SETSEL, 2, 5);
            assert_ne!(IsWindowEnabled(GetDlgItem(window, 110)), 0);
            // The status is now the draft message; only a completed response restores healthy status.
            assert!(!native_status::healthy(window));
            SendMessageW(window, WM_SETTINGCHANGE, 0, 0);
            wait(|| native_status::healthy(window));
            assert_eq!(
                SendMessageW(entries, LVM_GETNEXTITEM, usize::MAX, LVNI_SELECTED as isize),
                2
            );
            assert_eq!(text(editor), "second-unsaved");
            let (mut start, mut end) = (0u32, 0u32);
            SendMessageW(
                editor,
                EM_GETSEL,
                &mut start as *mut _ as usize,
                &mut end as *mut _ as isize,
            );
            assert_eq!((start, end), (2, 5));
            if GetForegroundWindow() == window {
                let mut info = GUITHREADINFO {
                    cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
                    ..Default::default()
                };
                assert_ne!(
                    GetGUIThreadInfo(
                        GetWindowThreadProcessId(window, std::ptr::null_mut()),
                        &mut info
                    ),
                    0
                );
                assert_eq!(info.hwndFocus, editor);
            }
            select(entries, 0);
            assert_eq!(IsWindowVisible(editor), 0);
            assert_eq!(text(preview), "first");
            select(entries, 2);
            assert_eq!(text(preview), "second-unsaved");
            SendMessageW(window, WM_COMMAND, 111, 0);
            wait(|| {
                IsWindowEnabled(preview) != 0
                    && SendMessageW(entries, LVM_GETNEXTITEM, usize::MAX, LVNI_SELECTED as isize)
                        == 0
            });
            assert_eq!(text(preview), "first");
            select(entries, 2);
            assert_eq!(text(preview), "third");
            assert_ne!(
                GetWindowLongPtrW(preview, GWL_STYLE) & ES_READONLY as isize,
                0
            );
            *external.lock().unwrap() = "first".into();
            SendMessageW(window, WM_SETTINGCHANGE, 0, 0);
            wait(|| {
                native_status::healthy(window) && SendMessageW(entries, LVM_GETITEMCOUNT, 0, 0) == 1
            });
            assert_eq!(
                SendMessageW(entries, LVM_GETNEXTITEM, usize::MAX, LVNI_SELECTED as isize),
                -1
            );
            assert_eq!(text(preview), "");
            assert_ne!(
                GetWindowLongPtrW(preview, GWL_STYLE) & ES_READONLY as isize,
                0
            );
            SendMessageW(window, WM_SETTINGCHANGE, 0, 0);
            SendMessageW(window, WM_TIMER, 1, 0);
            wait(|| native_status::healthy(window));
            assert_eq!(
                SendMessageW(entries, LVM_GETNEXTITEM, usize::MAX, LVNI_SELECTED as isize),
                -1
            );
            assert_eq!(text(preview), "");
            assert_ne!(
                GetWindowLongPtrW(preview, GWL_STYLE) & ES_READONLY as isize,
                0
            );
            select(entries, 0);
            assert_eq!(text(preview), "first");
            assert_ne!(
                GetWindowLongPtrW(preview, GWL_STYLE) & ES_READONLY as isize,
                0
            );
            select(GetDlgItem(window, 103), 1);
            assert_eq!(text(preview), "00 FF");
            SendMessageW(window, WM_SETTINGCHANGE, 0, 0);
            SendMessageW(window, WM_TIMER, 1, 0);
            wait(|| native_status::healthy(window));
            assert_eq!(text(preview), "00 FF");
            assert_ne!(
                GetWindowLongPtrW(preview, GWL_STYLE) & ES_READONLY as isize,
                0
            );
        });
        SendMessageW(window, WM_COMMAND, 151, 0);
        wait(|| {
            IsWindow(window) == 0
                || (IsWindowVisible(GetDlgItem(window, 153)) != 0
                    && IsWindowEnabled(GetDlgItem(window, 153)) != 0)
        });
        if IsWindow(window) != 0 {
            SendMessageW(window, WM_COMMAND, 153, 0);
        }
        result
    });
    desktop::run_with_startup(
        Fixture(value),
        directory.join("data"),
        Registration::default(),
        PathBuf::from("C:/Owned/app.exe"),
        false,
    )
    .unwrap();
    if let Err(error) = controller.join().unwrap() {
        std::panic::resume_unwind(error);
    }
}
