//! Exercise observation while editing through the real window, in an owned child.
use crate::native_status;
use environment_variable_manager::{
    desktop,
    entry_expansion::Builtins,
    startup::{RegistrationState, StartupRegistration},
    Application, RegistryReader, RegistryWriter, Scope, Variable,
};
use std::{
    path::PathBuf,
    process::Command,
    sync::{
        atomic::{AtomicU8, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::MapWindowPoints,
    UI::{
        Controls::*,
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::{IsWindowEnabled, VK_ESCAPE, VK_F2, VK_RETURN, VK_TAB},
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
#[derive(Clone)]
struct PreviewRegistry {
    saved: Arc<Mutex<Vec<Variable>>>,
    writes: Arc<Mutex<Vec<Variable>>>,
    read_pause: Arc<AtomicU8>,
}
impl RegistryReader for PreviewRegistry {
    fn read_scope(&self, scope: Scope) -> Result<Vec<Variable>, String> {
        if scope == Scope::User
            && self
                .read_pause
                .compare_exchange(1, 2, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
        {
            while self.read_pause.load(Ordering::SeqCst) == 2 {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        Ok(self
            .saved
            .lock()
            .unwrap()
            .iter()
            .filter(|v| v.scope == scope)
            .cloned()
            .collect())
    }
}
impl RegistryWriter for PreviewRegistry {
    fn write_user(&self, value: &Variable) -> Result<(), String> {
        let mut saved = self.saved.lock().unwrap();
        let current = saved
            .iter_mut()
            .find(|v| v.scope == value.scope && v.name == value.name)
            .unwrap();
        *current = value.clone();
        self.writes.lock().unwrap().push(value.clone());
        Ok(())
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
#[track_caller]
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
#[test]
fn inline_editor_previews_owned_windows_paths_and_saves_literal_entries() {
    run_child("entry_refresh::preview_child");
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
            let editor = GetDlgItem(window, 114);
            let header = SendMessageW(entries, LVM_GETHEADER, 0, 0) as HWND;
            let mut client = RECT::default();
            GetClientRect(entries, &mut client);
            let blank = ((client.bottom - 2) as isize) << 16 | 5;
            assert!(client.bottom - 2 > value_cell(entries, 2).bottom);
            for (target, position) in [(header, (5 << 16) | 5), (entries, blank)] {
                let search = GetDlgItem(window, 101);
                SendMessageW(search, EM_SETMODIFY, 0, 0);
                PostMessageW(target, WM_LBUTTONDBLCLK, 1, position);
                PostMessageW(target, WM_LBUTTONUP, 0, position);
                // Wait until the UI thread has dispatched the posted mouse gesture.
                PostMessageW(search, EM_SETMODIFY, 1, 0);
                wait(|| SendMessageW(search, EM_GETMODIFY, 0, 0) != 0);
                assert_eq!(IsWindowVisible(editor), 0);
            }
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
            assert_eq!(editor_accessible_name(editor), "Raw entry value");
            let cancelled: Vec<u16> = "cancel this".encode_utf16().chain(Some(0)).collect();
            SendMessageW(editor, EM_REPLACESEL, 1, cancelled.as_ptr() as isize);
            assert_eq!(text(preview), "cancel this");
            PostMessageW(editor, WM_KEYDOWN, VK_ESCAPE as usize, 0);
            wait(|| IsWindowVisible(editor) == 0);
            assert_eq!(text(preview), "second");
            let row_number = (point & !0xffff) | 5;
            PostMessageW(entries, WM_LBUTTONDBLCLK, 1, row_number);
            PostMessageW(entries, WM_LBUTTONUP, 0, row_number);
            wait(|| IsWindowVisible(editor) != 0);
            assert_eq!(text(editor), "second");
            assert_editor_position(entries, editor, 1);
            PostMessageW(editor, WM_KEYDOWN, VK_ESCAPE as usize, 0);
            wait(|| IsWindowVisible(editor) == 0);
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

// Query the native UI Automation client from the fixture controller thread.
// The two partial vtables follow IUIAutomation and IUIAutomationElement in UIAutomationClient.h.
unsafe fn editor_accessible_name(editor: HWND) -> String {
    use std::{
        ffi::c_void,
        ptr::{null, null_mut},
    };
    use windows_sys::{
        core::{BSTR, GUID},
        Win32::{System::Com::*, UI::Accessibility::CUIAutomation},
    };
    const IUNKNOWN_RELEASE: usize = 2;
    const AUTOMATION_ELEMENT_FROM_HANDLE: usize = 6;
    const ELEMENT_CURRENT_NAME: usize = 23;
    type Interface = *mut *const usize;
    type Release = unsafe extern "system" fn(Interface) -> u32;
    type ElementFromHandle = unsafe extern "system" fn(Interface, HWND, *mut Interface) -> i32;
    type CurrentName = unsafe extern "system" fn(Interface, *mut BSTR) -> i32;
    let iid = GUID::from_u128(0x30cbe57d_d9d0_452a_ab13_7ac5ac4825ee);
    assert!(CoInitializeEx(null(), COINIT_MULTITHREADED as u32) >= 0);
    let mut client: *mut c_void = null_mut();
    assert!(
        CoCreateInstance(
            &CUIAutomation,
            null_mut(),
            CLSCTX_INPROC_SERVER,
            &iid,
            &mut client
        ) >= 0
    );
    let client = client as Interface;
    let from_handle: ElementFromHandle =
        std::mem::transmute(*(*client).add(AUTOMATION_ELEMENT_FROM_HANDLE));
    let mut element = null_mut();
    assert!(from_handle(client, editor, &mut element) >= 0);
    let current_name: CurrentName = std::mem::transmute(*(*element).add(ELEMENT_CURRENT_NAME));
    let mut name: BSTR = null();
    assert!(current_name(element, &mut name) >= 0);
    let value = if name.is_null() {
        String::new()
    } else {
        String::from_utf16_lossy(std::slice::from_raw_parts(
            name,
            SysStringLen(name) as usize,
        ))
    };
    SysFreeString(name);
    for object in [element, client] {
        let release: Release = std::mem::transmute(*(*object).add(IUNKNOWN_RELEASE));
        release(object);
    }
    CoUninitialize();
    value
}

unsafe fn value_cell(entries: HWND, row: usize) -> RECT {
    let mut cell = RECT {
        left: LVIR_BOUNDS as i32,
        top: 1,
        ..Default::default()
    };
    assert_ne!(
        SendMessageW(
            entries,
            LVM_GETSUBITEMRECT,
            row,
            &mut cell as *mut _ as isize
        ),
        0
    );
    cell
}

#[track_caller]
unsafe fn assert_editor_position(entries: HWND, editor: HWND, row: usize) {
    let mut client = RECT::default();
    let mut header = RECT::default();
    let heading = SendMessageW(entries, LVM_GETHEADER, 0, 0) as HWND;
    assert_ne!(GetClientRect(entries, &mut client), 0);
    assert_ne!(GetClientRect(heading, &mut header), 0);
    let cell = value_cell(entries, row);
    let mut expected = [
        POINT {
            x: cell.left.max(0),
            y: cell.top.max(header.bottom),
        },
        POINT {
            x: cell.right.min(client.right),
            y: cell.bottom.min(client.bottom),
        },
    ];
    MapWindowPoints(entries, std::ptr::null_mut(), expected.as_mut_ptr(), 2);
    let mut actual = RECT::default();
    assert_ne!(GetWindowRect(editor, &mut actual), 0);
    assert_ne!(IsWindowVisible(editor), 0);
    assert_eq!(
        [actual.left, actual.top, actual.right, actual.bottom],
        [expected[0].x, expected[0].y, expected[1].x, expected[1].y],
        "editor should cover the visible portion of the selected value cell"
    );
}

#[test]
#[ignore = "executed only by the owned native child harness"]
fn preview_child() {
    const NAME: &str = "OwnedPaths";
    const RAW: &str = "%systemroot%\\System32;%USERPROFILE%\\bin;%DEPENDENCY%\\tail;duplicate;duplicate;first\rsecond\nthird\r\nlast;";
    const SAVED: &str = "%systemroot%\\System32;%USERPROFILE%\\bin;%DEPENDENCY%\\tail;duplicate;%USERPROFILE%\\tools;first\rsecond\nthird\r\nlast!;";
    let directory =
        PathBuf::from(std::env::var_os("EVM_ENTRY_REFRESH_FIXTURE").unwrap()).join("data");
    let registry = PreviewRegistry {
        saved: Arc::new(Mutex::new(vec![
            Variable::text(Scope::User, NAME, RAW, true),
            Variable::text(Scope::User, "Dependency", r"C:\First", false),
            Variable::text(Scope::System, NAME, r"%USERPROFILE%\bin;%unknown%\x", false),
            Variable::text(
                Scope::System,
                "ScrollRows",
                &(0..40)
                    .map(|row| format!("row-{row}"))
                    .collect::<Vec<_>>()
                    .join(";"),
                false,
            ),
        ])),
        writes: Arc::default(),
        read_pause: Arc::default(),
    };
    let observed = registry.clone();
    let query = Application::open(&registry, &directory);
    let controller = std::thread::spawn(move || unsafe {
        let mut window = std::ptr::null_mut();
        wait(|| {
            window =
                native_status::find_owned_window("EnvironmentManager.Main", std::process::id());
            !window.is_null() && native_status::healthy(window)
        });
        let result = std::panic::catch_unwind(|| {
            let variables = GetDlgItem(window, 103);
            let entries = GetDlgItem(window, 104);
            let preview = GetDlgItem(window, 105);
            let editor = GetDlgItem(window, 114);
            let save = GetDlgItem(window, 110);
            let start_row = |row| {
                select(entries, row);
                SendMessageW(entries, WM_KEYDOWN, VK_F2 as usize, 0);
                assert_ne!(IsWindowVisible(editor), 0);
            };
            let replace = |value: &str| {
                let input: Vec<u16> = value.encode_utf16().chain(Some(0)).collect();
                SendMessageW(editor, EM_SETSEL, 0, -1);
                SendMessageW(editor, EM_REPLACESEL, 1, input.as_ptr() as isize);
            };
            let finish = |key: u16| {
                PostMessageW(editor, WM_KEYDOWN, key as usize, 0);
                wait(|| IsWindowVisible(editor) == 0);
            };

            select(variables, 2);
            assert_eq!(text(preview), r"D:\Profiles\Alex\bin");
            select(entries, 1);
            assert_eq!(text(preview), r"%unknown%\x");
            assert!(text(GetWindow(preview, GW_HWNDPREV)).contains("incomplete expansion"));
            select(variables, 1);
            assert_eq!(text(preview), r"C:\Windows\System32");
            assert_eq!(SendMessageW(variables, LVM_GETITEMCOUNT, 0, 0), 4);
            assert_eq!(SendMessageW(entries, LVM_GETITEMCOUNT, 0, 0), 7);

            SendMessageW(preview, EM_SETSEL, 0, -1);
            assert_eq!(
                SendMessageW(preview, EM_GETSEL, 0, 0),
                (r"C:\Windows\System32".len() << 16) as isize
            );
            SendMessageW(preview, WM_CLEAR, 0, 0);
            SendMessageW(preview, WM_CHAR, b'X' as usize, 0);
            assert_eq!(text(preview), r"C:\Windows\System32");
            assert_eq!(IsWindowEnabled(save), 0);

            start_row(2);
            let mut bounds = RECT::default();
            assert_ne!(GetWindowRect(window, &mut bounds), 0);
            let dpi = GetDpiForWindow(window) as usize;
            let flags = SWP_NOMOVE | SWP_NOACTIVATE | SWP_NOZORDER;
            assert_ne!(
                SetWindowPos(
                    window,
                    std::ptr::null_mut(),
                    0,
                    0,
                    bounds.right - bounds.left + 80,
                    bounds.bottom - bounds.top + 60,
                    flags
                ),
                0
            );
            assert_editor_position(entries, editor, 2);
            let larger_dpi = dpi + 24;
            let larger = RECT {
                right: bounds.left + (bounds.right - bounds.left) * larger_dpi as i32 / dpi as i32,
                bottom: bounds.top + (bounds.bottom - bounds.top) * larger_dpi as i32 / dpi as i32,
                ..bounds
            };
            SendMessageW(
                window,
                WM_DPICHANGED,
                larger_dpi << 16 | larger_dpi,
                &larger as *const _ as isize,
            );
            assert_editor_position(entries, editor, 2);
            SendMessageW(
                window,
                WM_DPICHANGED,
                dpi << 16 | dpi,
                &bounds as *const _ as isize,
            );
            assert_editor_position(entries, editor, 2);
            assert_eq!(text(editor), r"%DEPENDENCY%\tail");
            assert_eq!(text(preview), r"C:\First\tail");
            SendMessageW(editor, EM_SETSEL, 2, 5);
            {
                let mut saved = observed.saved.lock().unwrap();
                let dependency = saved.iter_mut().find(|v| v.name == "Dependency").unwrap();
                *dependency = Variable::text(Scope::User, "Dependency", r"D:\Next;D:\Other", false);
            }
            SendMessageW(window, WM_SETTINGCHANGE, 0, 0);
            wait(|| {
                text(preview) == r"%DEPENDENCY%\tail"
                    && IsWindowEnabled(GetDlgItem(window, 113)) != 0
            });
            assert_ne!(IsWindowVisible(editor), 0);
            assert_eq!(text(editor), r"%DEPENDENCY%\tail");
            assert_eq!(SendMessageW(editor, EM_GETSEL, 0, 0), 5 << 16 | 2);
            assert_eq!(SendMessageW(entries, LVM_GETITEMCOUNT, 0, 0), 7);
            assert!(observed.writes.lock().unwrap().is_empty());
            assert!(query
                .history(Some((Scope::User, NAME)), 0, 10)
                .unwrap()
                .is_empty());
            finish(VK_RETURN);

            start_row(6);
            assert_eq!(text(editor), "");
            replace("invalid;entry");
            assert_eq!(IsWindowEnabled(save), 0);
            finish(VK_ESCAPE);
            assert_eq!(text(preview), "");

            start_row(5);
            assert_eq!(text(editor), "first\rsecond\nthird\r\nlast");
            SendMessageW(editor, EM_SETSEL, usize::MAX, -1);
            let exclamation = [b'!' as u16, 0];
            SendMessageW(editor, EM_REPLACESEL, 1, exclamation.as_ptr() as isize);
            finish(VK_RETURN);

            start_row(4);
            assert_eq!(text(editor), "duplicate");
            replace(r"%USERPROFILE%\tools");
            assert_eq!(text(preview), r"D:\Profiles\Alex\tools");
            assert_ne!(IsWindowEnabled(save), 0);
            SendMessageW(save, BM_CLICK, 0, 0);
            wait(|| {
                observed.writes.lock().unwrap().len() == 1
                    && query
                        .history(Some((Scope::User, NAME)), 0, 10)
                        .unwrap()
                        .len()
                        == 1
            });
            let writes = observed.writes.lock().unwrap();
            assert_eq!(&*writes, &[Variable::text(Scope::User, NAME, SAVED, true)]);
            let history = query.history(Some((Scope::User, NAME)), 0, 10).unwrap();
            assert_eq!(
                history[0].before.as_ref().unwrap().raw_text().as_deref(),
                Some(RAW)
            );
            assert_eq!(
                history[0].after.as_ref().unwrap().raw_text().as_deref(),
                Some(SAVED)
            );
            assert_eq!(history[0].after.as_ref().unwrap().registry_type, 2);
            drop(writes);
            wait(|| IsWindowEnabled(GetDlgItem(window, 113)) != 0);

            observed.read_pause.store(1, Ordering::SeqCst);
            SendMessageW(window, WM_SETTINGCHANGE, 0, 0);
            wait(|| observed.read_pause.load(Ordering::SeqCst) == 2);
            select(entries, 2);
            let idle_preview = text(preview);
            observed.read_pause.store(0, Ordering::SeqCst);
            assert_eq!(idle_preview, r"%DEPENDENCY%\tail");
            wait(|| IsWindowEnabled(GetDlgItem(window, 113)) != 0);

            let search = GetDlgItem(window, 101);
            let query: Vec<u16> = "System32".encode_utf16().chain(Some(0)).collect();
            SendMessageW(search, WM_SETTEXT, 0, query.as_ptr() as isize);
            assert_eq!(SendMessageW(variables, LVM_GETITEMCOUNT, 0, 0), 1);
            start_row(0);
            assert_eq!(text(preview), r"C:\Windows\System32");
            SendMessageW(editor, EM_SETSEL, usize::MAX, -1);
            {
                let mut saved = observed.saved.lock().unwrap();
                let variable = saved
                    .iter_mut()
                    .find(|v| v.scope == Scope::User && v.name == NAME)
                    .unwrap();
                *variable = Variable::text(Scope::User, NAME, "external", true);
            }
            observed.read_pause.store(1, Ordering::SeqCst);
            SendMessageW(window, WM_SETTINGCHANGE, 0, 0);
            wait(|| observed.read_pause.load(Ordering::SeqCst) == 2);
            SendMessageW(editor, WM_CHAR, b'!' as usize, 0);
            let during_refresh = text(editor);
            let preview_during_refresh = text(preview);
            observed.read_pause.store(0, Ordering::SeqCst);
            assert_eq!(during_refresh, r"%systemroot%\System32!");
            assert_eq!(preview_during_refresh, r"C:\Windows\System32!");
            wait(|| IsWindowEnabled(GetDlgItem(window, 113)) != 0);
            assert_ne!(IsWindowVisible(editor), 0);
            assert_eq!(text(editor), r"%systemroot%\System32!");
            assert_eq!(text(preview), r"C:\Windows\System32!");
            assert_eq!(IsWindowEnabled(save), 0, "external conflict blocks Save");
            assert_eq!(observed.writes.lock().unwrap().len(), 1);
            assert_eq!(SendMessageW(variables, LVM_GETITEMCOUNT, 0, 0), 1);
            SendMessageW(search, WM_SETTEXT, 0, [0u16].as_ptr() as isize);
            SendMessageW(window, WM_COMMAND, 111, 0);
            wait(|| text(preview) == "external");
            assert_eq!(IsWindowVisible(editor), 0);

            for (key, expected) in [
                (VK_TAB, "external?"),
                (VK_RETURN, "external?"),
                (VK_ESCAPE, "external"),
            ] {
                start_row(0);
                SendMessageW(editor, EM_SETSEL, usize::MAX, -1);
                observed.read_pause.store(1, Ordering::SeqCst);
                SendMessageW(window, WM_SETTINGCHANGE, 0, 0);
                wait(|| observed.read_pause.load(Ordering::SeqCst) == 2);
                SendMessageW(editor, WM_CHAR, b'?' as usize, 0);
                finish(key);
                assert_eq!(text(preview), expected);
                observed.read_pause.store(0, Ordering::SeqCst);
                wait(|| IsWindowEnabled(GetDlgItem(window, 113)) != 0);
                assert_eq!(text(preview), expected);
                assert_eq!(IsWindowEnabled(save) != 0, key != VK_ESCAPE);
                SendMessageW(window, WM_COMMAND, 111, 0);
                wait(|| {
                    text(preview) == "external" && IsWindowEnabled(GetDlgItem(window, 113)) != 0
                });
            }

            observed
                .saved
                .lock()
                .unwrap()
                .retain(|v| v.scope != Scope::User || v.name != NAME);
            SendMessageW(window, WM_SETTINGCHANGE, 0, 0);
            wait(|| SendMessageW(variables, LVM_GETITEMCOUNT, 0, 0) == 3);
            assert_eq!(
                SendMessageW(
                    variables,
                    LVM_GETNEXTITEM,
                    usize::MAX,
                    LVNI_SELECTED as isize
                ),
                -1
            );
            assert_eq!(SendMessageW(entries, LVM_GETITEMCOUNT, 0, 0), 0);
            assert_eq!(text(preview), "");
            let query: Vec<u16> = "Dependency".encode_utf16().chain(Some(0)).collect();
            SendMessageW(search, WM_SETTEXT, 0, query.as_ptr() as isize);
            assert_eq!(SendMessageW(variables, LVM_GETITEMCOUNT, 0, 0), 1);
            assert_eq!(
                SendMessageW(
                    variables,
                    LVM_GETNEXTITEM,
                    usize::MAX,
                    LVNI_SELECTED as isize
                ),
                -1,
                "changing the search must not implicitly select another variable"
            );
            select(variables, 0);
            assert_eq!(text(preview), r"D:\Next");

            SendMessageW(search, WM_SETTEXT, 0, [0u16].as_ptr() as isize);
            assert_eq!(SendMessageW(variables, LVM_GETITEMCOUNT, 0, 0), 3);
            select(variables, 2);
            start_row(2);
            assert_eq!(text(editor), "row-2");
            assert_editor_position(entries, editor, 2);
            let row = value_cell(entries, 2);
            SendMessageW(entries, WM_VSCROLL, SB_LINEDOWN as usize, 0);
            assert_ne!(value_cell(entries, 2).top, row.top);
            assert_editor_position(entries, editor, 2);
            assert_ne!(
                SendMessageW(entries, LVM_SCROLL, 0, (row.top - row.bottom) as isize),
                0
            );
            assert_eq!(value_cell(entries, 2).top, row.top);
            assert_editor_position(entries, editor, 2);
            replace("pending-row-2");
            assert_ne!(IsWindowEnabled(save), 0);
            SendMessageW(entries, WM_VSCROLL, SB_BOTTOM as usize, 0);
            assert_eq!(IsWindowVisible(editor), 0);
            assert_eq!(text(preview), "pending-row-2");
            assert_ne!(IsWindowEnabled(save), 0);
            assert_eq!(observed.writes.lock().unwrap().len(), 1);
            SendMessageW(window, WM_COMMAND, 111, 0);
            wait(|| IsWindowEnabled(GetDlgItem(window, 113)) != 0);
            select(entries, 2);
            assert_eq!(text(preview), "row-2");
            start_row(2);
            replace("retained draft");
            {
                let mut values = observed.saved.lock().unwrap();
                let value = values.iter_mut().find(|v| v.name == "ScrollRows").unwrap();
                value.registry_type = 3;
                value.bytes = vec![0xca, 0xfe];
            }
            observed.read_pause.store(1, Ordering::SeqCst);
            SendMessageW(window, WM_SETTINGCHANGE, 0, 0);
            wait(|| observed.read_pause.load(Ordering::SeqCst) == 2);
            observed.read_pause.store(0, Ordering::SeqCst);
            wait(|| IsWindowEnabled(GetDlgItem(window, 113)) != 0);
            wait(|| {
                let mut child = GetWindow(window, GW_CHILD);
                while !child.is_null() {
                    let detail = text(child);
                    if detail.contains("registry type 3") && detail.contains("Conflict") {
                        return IsWindowEnabled(search) != 0;
                    }
                    child = GetWindow(child, GW_HWNDNEXT);
                }
                false
            });
            assert_eq!(text(preview), "retained draft");
            assert_eq!(IsWindowEnabled(save), 0);
            assert_eq!(
                IsWindowEnabled(GetDlgItem(window, 106)),
                0,
                "binary value cannot add an entry"
            );
            assert_eq!(IsWindowVisible(editor), 0);
            SendMessageW(entries, WM_KEYDOWN, VK_F2 as usize, 0);
            assert_eq!(
                IsWindowVisible(editor),
                0,
                "binary value cannot start a row edit"
            );
            SendMessageW(window, WM_COMMAND, 111, 0);
            wait(|| text(preview) == "CA FE");
            observed.saved.lock().unwrap().push(Variable::text(
                Scope::User,
                "PATH",
                r"%SystemRoot%\System32;%PATH%",
                true,
            ));
            SendMessageW(window, WM_SETTINGCHANGE, 0, 0);
            wait(|| SendMessageW(variables, LVM_GETITEMCOUNT, 0, 0) == 4);
            select(variables, 0);
            start_row(0);
            replace("%SystemRoot% %Dependency%");
            assert_eq!(text(preview), r"C:\Windows %Dependency%");
            finish(VK_ESCAPE);
            select(variables, 1);
            select(entries, 0);
            assert_eq!(text(preview), r"C:\Windows\System32");
            select(entries, 1);
            assert_eq!(text(preview), "%PATH%");
            assert!(!text(GetWindow(preview, GW_HWNDPREV)).contains("incomplete expansion"));
            {
                let mut values = observed.saved.lock().unwrap();
                *values.iter_mut().find(|v| v.name == "PATH").unwrap() =
                    Variable::text(Scope::User, "PATH", r"C:\Tools;%ALIAS%", true);
                values.push(Variable::text(Scope::User, "ALIAS", "%PATH%", true));
            }
            SendMessageW(window, WM_SETTINGCHANGE, 0, 0);
            wait(|| SendMessageW(variables, LVM_GETITEMCOUNT, 0, 0) == 5);
            select(entries, 1);
            assert_eq!(text(preview), "%PATH%");
            assert!(!text(GetWindow(preview, GW_HWNDPREV)).contains("incomplete expansion"));
        });
        observed.read_pause.store(0, Ordering::SeqCst);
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
    desktop::run_with_preview_builtins(
        registry,
        directory,
        Registration::default(),
        PathBuf::from("C:/Owned/app.exe"),
        false,
        Builtins::new(Some(r"C:\Windows".into()), Some(r"D:\Profiles\Alex".into())),
    )
    .unwrap();
    if let Err(error) = controller.join().unwrap() {
        std::panic::resume_unwind(error);
    }
}
