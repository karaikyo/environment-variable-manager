//! Optional non-KnownDLL dependencies are loaded only from System32, after main.
use std::{ffi::CStr, ptr::null_mut, sync::OnceLock};
use windows_sys::{
    core::BOOL,
    Win32::{
        Foundation::{HMODULE, HWND, LPARAM, LRESULT, WPARAM},
        System::LibraryLoader::*,
        UI::{Controls::*, Shell::SUBCLASSPROC},
    },
};
struct Library(HMODULE);
impl Drop for Library {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::Foundation::FreeLibrary(self.0);
        }
    }
}
fn load_system(name: &str) -> Result<Library, String> {
    let name: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    let module = unsafe { LoadLibraryExW(name.as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
    if module.is_null() {
        return Err("Cannot load required Windows system library".into());
    }
    Ok(Library(module))
}
pub(crate) fn random_bytes(bytes: &mut [u8]) -> Result<(), String> {
    let library = load_system("bcrypt.dll")?;
    let function = unsafe { GetProcAddress(library.0, c"BCryptGenRandom".as_ptr().cast()) }
        .ok_or("Windows randomness unavailable")?;
    let function: unsafe extern "system" fn(*mut core::ffi::c_void, *mut u8, u32, u32) -> i32 =
        unsafe { std::mem::transmute(function) };
    if unsafe {
        function(
            null_mut(),
            bytes.as_mut_ptr(),
            bytes
                .len()
                .try_into()
                .map_err(|_| "Oversized random buffer")?,
            2,
        )
    } < 0
    {
        return Err("Windows randomness failed".into());
    }
    Ok(())
}

pub(crate) struct CommonControls {
    pub(crate) set_window_subclass:
        unsafe extern "system" fn(HWND, SUBCLASSPROC, usize, usize) -> BOOL,
    pub(crate) remove_window_subclass: unsafe extern "system" fn(HWND, SUBCLASSPROC, usize) -> BOOL,
    pub(crate) def_subclass_proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
}

pub(crate) fn init_controls() -> Result<&'static CommonControls, String> {
    static CONTROLS: OnceLock<Result<CommonControls, String>> = OnceLock::new();
    CONTROLS
        .get_or_init(|| {
            let library = load_system("comctl32.dll")?;
            let subclass_export = |name: &CStr| {
                unsafe { GetProcAddress(library.0, name.as_ptr().cast()) }
                    .ok_or("Windows common controls subclassing unavailable")
            };
            let subclass = CommonControls {
                set_window_subclass: unsafe {
                    std::mem::transmute::<
                        unsafe extern "system" fn() -> isize,
                        unsafe extern "system" fn(HWND, SUBCLASSPROC, usize, usize) -> BOOL,
                    >(subclass_export(c"SetWindowSubclass")?)
                },
                remove_window_subclass: unsafe {
                    std::mem::transmute::<
                        unsafe extern "system" fn() -> isize,
                        unsafe extern "system" fn(HWND, SUBCLASSPROC, usize) -> BOOL,
                    >(subclass_export(c"RemoveWindowSubclass")?)
                },
                def_subclass_proc: unsafe {
                    std::mem::transmute::<
                        unsafe extern "system" fn() -> isize,
                        unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
                    >(subclass_export(c"DefSubclassProc")?)
                },
            };
            let function =
                unsafe { GetProcAddress(library.0, c"InitCommonControlsEx".as_ptr().cast()) }
                    .ok_or("Windows common controls unavailable")?;
            let function: unsafe extern "system" fn(*const INITCOMMONCONTROLSEX) -> i32 =
                unsafe { std::mem::transmute(function) };
            let controls = INITCOMMONCONTROLSEX {
                dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
                // Button/edit/static/combobox classes are intrinsic to User32.
                // Register only the common-controls classes this app uses.
                dwICC: ICC_LISTVIEW_CLASSES,
            };
            if unsafe { function(&controls) } == 0 {
                return Err("Cannot initialize Windows common controls".into());
            }
            // Window class procedures remain in this module for the process lifetime.
            std::mem::forget(library);
            Ok(subclass)
        })
        .as_ref()
        .map_err(Clone::clone)
}
