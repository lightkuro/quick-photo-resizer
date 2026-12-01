//! "Quick Resize" for the modern Windows 11 right-click menu.
//!
//! Windows 11 only shows third-party entries in its top-level menu when they
//! are `IExplorerCommand` handlers that belong to a signed package. This DLL
//! is that handler; `packaging/win11` holds the package manifest and the
//! scripts that sign and register it.
//!
//! The DLL has no settings of its own. The app writes the menu it wants to
//! `HKCU\Software\QuickPhotoResizer\Menu` whenever presets change, and every
//! entry simply starts `quick-photo-resizer.exe` with the right arguments.
#![cfg(windows)]
#![allow(non_snake_case)]

use std::ffi::c_void;
use std::os::windows::process::CommandExt;
use std::sync::atomic::{AtomicUsize, Ordering};
use windows::core::{implement, IUnknown, Interface, Ref, Result, BOOL, GUID, HRESULT, HSTRING, PWSTR};
use windows::Win32::Foundation::{CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_NOTIMPL, E_POINTER, S_FALSE, S_OK};
use windows::Win32::System::Com::{CoTaskMemFree, IBindCtx, IClassFactory, IClassFactory_Impl};
use windows::Win32::UI::Shell::{
    IEnumExplorerCommand, IEnumExplorerCommand_Impl, IExplorerCommand, IExplorerCommand_Impl, IShellItemArray,
    SHStrDupW, SIGDN_FILESYSPATH,
};

/// Must match the Clsid in packaging/win11/AppxManifest.xml.
const CLSID_QUICK_RESIZE: GUID = GUID::from_u128(0x7B1E6C3A_52C4_4F0E_9B0D_5D2C9A6E41F7);
const MENU_KEY: &str = "Software\\QuickPhotoResizer\\Menu";

// Values from shobjidl_core.h (EXPCMDSTATE / EXPCMDFLAGS).
const ECS_ENABLED: u32 = 0;
const ECS_HIDDEN: u32 = 2;
const ECF_DEFAULT: u32 = 0;
const ECF_HASSUBCOMMANDS: u32 = 0x1;
const ECF_ISSEPARATOR: u32 = 0x8;

#[derive(Clone)]
struct Entry {
    title: String,
    args: String,
    folders: bool,
    separator: bool,
    single: bool,
}

struct Menu {
    exe: String,
    entries: Vec<Entry>,
}

/// The menu the app last published, or `None` when it is switched off.
fn read_menu() -> Option<Menu> {
    let key = windows_registry::CURRENT_USER.open(MENU_KEY).ok()?;
    let exe = key.get_string("Exe").ok()?;
    let mut names: Vec<String> = key.keys().ok()?.collect();
    names.sort();
    let entries: Vec<Entry> = names
        .iter()
        .filter_map(|name| {
            let item = key.open(name).ok()?;
            let flag = |value: &str| item.get_u32(value).unwrap_or(0) != 0;
            Some(Entry {
                title: item.get_string("Title").ok()?,
                args: item.get_string("Args").unwrap_or_default(),
                folders: flag("Folders"),
                separator: flag("Separator"),
                single: flag("Single"),
            })
        })
        .collect();
    (!entries.is_empty()).then_some(Menu { exe, entries })
}

/// File-system paths of the selected items.
fn selected_paths(items: Ref<IShellItemArray>) -> Vec<String> {
    let Some(items) = items.as_ref() else { return Vec::new() };
    let mut paths = Vec::new();
    unsafe {
        for index in 0..items.GetCount().unwrap_or(0) {
            let Ok(item) = items.GetItemAt(index) else { continue };
            if let Ok(name) = item.GetDisplayName(SIGDN_FILESYSPATH) {
                if let Ok(path) = name.to_string() {
                    paths.push(path);
                }
                CoTaskMemFree(Some(name.0 as *const c_void));
            }
        }
    }
    paths
}

fn dup(text: &str) -> Result<PWSTR> {
    unsafe { SHStrDupW(&HSTRING::from(text)) }
}

/// A path as one command-line argument. Windows paths cannot contain quotes;
/// a trailing backslash must be doubled so it does not escape the closing quote.
fn quoted(path: &str) -> String {
    let path = path.replace('"', "");
    if path.ends_with('\\') {
        format!("\"{path}\\\"")
    } else {
        format!("\"{path}\"")
    }
}

fn launch(exe: &str, args: &str, paths: &[String]) {
    let mut line = String::new();
    if !args.is_empty() {
        line.push_str(args);
        line.push(' ');
    }
    line.push_str(&paths.iter().map(|p| quoted(p)).collect::<Vec<_>>().join(" "));
    let _ = std::process::Command::new(exe).raw_arg(line).spawn();
}

// ---------------------------------------------------------------------------

/// The top-level "Quick Resize" entry.
#[implement(IExplorerCommand)]
struct RootCommand;

impl IExplorerCommand_Impl for RootCommand_Impl {
    fn GetTitle(&self, _items: Ref<IShellItemArray>) -> Result<PWSTR> {
        dup("Quick Resize")
    }

    fn GetIcon(&self, _items: Ref<IShellItemArray>) -> Result<PWSTR> {
        match read_menu() {
            Some(menu) => dup(&format!("{},0", menu.exe)),
            None => Err(E_NOTIMPL.into()),
        }
    }

    fn GetToolTip(&self, _items: Ref<IShellItemArray>) -> Result<PWSTR> {
        Err(E_NOTIMPL.into())
    }

    fn GetCanonicalName(&self) -> Result<GUID> {
        Ok(CLSID_QUICK_RESIZE)
    }

    fn GetState(&self, _items: Ref<IShellItemArray>, _ok_to_be_slow: BOOL) -> Result<u32> {
        Ok(if read_menu().is_some() { ECS_ENABLED } else { ECS_HIDDEN })
    }

    fn Invoke(&self, _items: Ref<IShellItemArray>, _context: Ref<IBindCtx>) -> Result<()> {
        Ok(())
    }

    fn GetFlags(&self) -> Result<u32> {
        Ok(ECF_HASSUBCOMMANDS)
    }

    fn EnumSubCommands(&self) -> Result<IEnumExplorerCommand> {
        let mut lines: Vec<Option<Entry>> = Vec::new();
        let menu = read_menu().unwrap_or(Menu { exe: String::new(), entries: Vec::new() });
        for entry in menu.entries {
            if entry.separator {
                lines.push(None);
            }
            lines.push(Some(entry));
        }
        Ok(CommandList { exe: menu.exe, lines, next: AtomicUsize::new(0) }.into())
    }
}

/// One line of the submenu (`entry: None` draws a separator).
#[implement(IExplorerCommand)]
struct SubCommand {
    exe: String,
    entry: Option<Entry>,
}

impl IExplorerCommand_Impl for SubCommand_Impl {
    fn GetTitle(&self, _items: Ref<IShellItemArray>) -> Result<PWSTR> {
        dup(self.entry.as_ref().map(|e| e.title.as_str()).unwrap_or(""))
    }

    fn GetIcon(&self, _items: Ref<IShellItemArray>) -> Result<PWSTR> {
        Err(E_NOTIMPL.into())
    }

    fn GetToolTip(&self, _items: Ref<IShellItemArray>) -> Result<PWSTR> {
        Err(E_NOTIMPL.into())
    }

    fn GetCanonicalName(&self) -> Result<GUID> {
        Ok(GUID::zeroed())
    }

    fn GetState(&self, items: Ref<IShellItemArray>, _ok_to_be_slow: BOOL) -> Result<u32> {
        let Some(entry) = &self.entry else { return Ok(ECS_ENABLED) };
        let paths = selected_paths(items);
        let has_folder = paths.iter().any(|p| std::path::Path::new(p).is_dir());
        let hidden = paths.is_empty() || (entry.single && paths.len() > 1) || (!entry.folders && has_folder);
        Ok(if hidden { ECS_HIDDEN } else { ECS_ENABLED })
    }

    fn Invoke(&self, items: Ref<IShellItemArray>, _context: Ref<IBindCtx>) -> Result<()> {
        let Some(entry) = &self.entry else { return Ok(()) };
        let paths = selected_paths(items);
        if paths.is_empty() {
            return Ok(());
        }
        if entry.single {
            launch(&self.exe, &entry.args, &paths[..1]);
        } else {
            // Stay well under the 32k command-line limit.
            let mut batch: Vec<String> = Vec::new();
            let mut length = 0;
            for path in paths {
                if length + path.len() > 24_000 && !batch.is_empty() {
                    launch(&self.exe, &entry.args, &batch);
                    batch.clear();
                    length = 0;
                }
                length += path.len() + 3;
                batch.push(path);
            }
            launch(&self.exe, &entry.args, &batch);
        }
        Ok(())
    }

    fn GetFlags(&self) -> Result<u32> {
        Ok(if self.entry.is_some() { ECF_DEFAULT } else { ECF_ISSEPARATOR })
    }

    fn EnumSubCommands(&self) -> Result<IEnumExplorerCommand> {
        Err(E_NOTIMPL.into())
    }
}

/// Hands the submenu lines to Explorer one at a time (`None` is a separator).
#[implement(IEnumExplorerCommand)]
struct CommandList {
    exe: String,
    lines: Vec<Option<Entry>>,
    next: AtomicUsize,
}

impl IEnumExplorerCommand_Impl for CommandList_Impl {
    fn Next(&self, count: u32, out: *mut Option<IExplorerCommand>, fetched: *mut u32) -> HRESULT {
        if out.is_null() {
            return E_POINTER;
        }
        let mut written = 0u32;
        while written < count {
            let Some(line) = self.lines.get(self.next.load(Ordering::Relaxed)) else { break };
            let command: IExplorerCommand = SubCommand { exe: self.exe.clone(), entry: line.clone() }.into();
            // The caller's buffer is uninitialised, so write without dropping.
            unsafe { out.add(written as usize).write(Some(command)) };
            self.next.fetch_add(1, Ordering::Relaxed);
            written += 1;
        }
        if !fetched.is_null() {
            unsafe { *fetched = written };
        }
        if written == count { S_OK } else { S_FALSE }
    }

    fn Skip(&self, count: u32) -> Result<()> {
        let target = (self.next.load(Ordering::Relaxed) + count as usize).min(self.lines.len());
        self.next.store(target, Ordering::Relaxed);
        Ok(())
    }

    fn Reset(&self) -> Result<()> {
        self.next.store(0, Ordering::Relaxed);
        Ok(())
    }

    fn Clone(&self) -> Result<IEnumExplorerCommand> {
        let next = AtomicUsize::new(self.next.load(Ordering::Relaxed));
        Ok(CommandList { exe: self.exe.clone(), lines: self.lines.clone(), next }.into())
    }
}

#[implement(IClassFactory)]
struct Factory;

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(&self, outer: Ref<IUnknown>, iid: *const GUID, object: *mut *mut c_void) -> Result<()> {
        if object.is_null() || iid.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe { *object = std::ptr::null_mut() };
        if outer.is_some() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let command: IExplorerCommand = RootCommand.into();
        unsafe { command.query(iid, object).ok() }
    }

    fn LockServer(&self, _lock: BOOL) -> Result<()> {
        Ok(())
    }
}

/// # Safety
/// Called by COM with valid pointers.
#[no_mangle]
pub unsafe extern "system" fn DllGetClassObject(clsid: *const GUID, iid: *const GUID, object: *mut *mut c_void) -> HRESULT {
    if clsid.is_null() || iid.is_null() || object.is_null() {
        return E_POINTER;
    }
    *object = std::ptr::null_mut();
    if *clsid != CLSID_QUICK_RESIZE {
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    let factory: IClassFactory = Factory.into();
    factory.query(iid, object)
}

/// The surrogate host owns the DLL's lifetime; never ask to be unloaded early.
#[no_mangle]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    S_FALSE
}
