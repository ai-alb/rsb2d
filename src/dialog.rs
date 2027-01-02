//! The system's file and folder dialogs. None: cancelled, or the dialog could not be shown.

use std::ffi::{c_void, OsStr, OsString};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{FileOpenDialog, FileSaveDialog, IFileDialog, IShellItem, SHCreateItemFromParsingName, FOS_PICKFOLDERS, SIGDN_FILESYSPATH};

/// Asks for a folder, opened at `start` when there is one.
pub fn folder(owner: HWND, start: Option<&Path>) -> Option<PathBuf> {
    with_com(|| unsafe {
        let dialog: IFileDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        if let Some(start) = start.and_then(Path::to_str) {
            // the shell does not take the `\\?\` form
            let start = wide(OsStr::new(start.strip_prefix(r"\\?\").unwrap_or(start)));
            if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(start.as_ptr()), None) {
                dialog.SetFolder(&item)?;
            }
        }
        dialog.SetOptions(FOS_PICKFOLDERS)?;
        chosen(&dialog, owner)
    })
}

/// Asks for a `.txt` file to read.
pub fn open_text(owner: HWND) -> Option<PathBuf> {
    with_com(|| unsafe {
        let dialog: IFileDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        text_only(&dialog)?;
        chosen(&dialog, owner)
    })
}

/// Asks where to save a `.txt` file, `name` filled in.
pub fn save_text(owner: HWND, name: &str) -> Option<PathBuf> {
    with_com(|| unsafe {
        let dialog: IFileDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?;
        text_only(&dialog)?;
        let name = wide(OsStr::new(name));
        dialog.SetFileName(PCWSTR(name.as_ptr()))?;
        chosen(&dialog, owner)
    })
}

unsafe fn text_only(dialog: &IFileDialog) -> windows::core::Result<()> {
    unsafe {
        dialog.SetDefaultExtension(w!("txt"))?;
        dialog.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: w!("Text"), pszSpec: w!("*.txt") }])
    }
}

unsafe fn chosen(dialog: &IFileDialog, owner: HWND) -> windows::core::Result<PathBuf> {
    unsafe {
        dialog.Show(Some(owner))?;
        let name = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = PathBuf::from(OsString::from_wide(name.as_wide()));
        CoTaskMemFree(Some(name.0 as *const c_void));
        Ok(path)
    }
}

/// Runs `f` with COM ready on this thread. What `f` makes is dropped before COM is let go.
fn with_com(f: impl FnOnce() -> windows::core::Result<PathBuf>) -> Option<PathBuf> {
    if unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }.is_err() {
        return None;
    }
    let out = f().ok();
    unsafe { CoUninitialize() };
    out
}

fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(Some(0)).collect()
}
