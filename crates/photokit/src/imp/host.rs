//! The running process, as the system sees it.

use std::ffi::{CStr, OsStr};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use objc2_foundation::{NSBundle, ns_string};

use crate::guard::{Account, Host};

/// The running process, as the system sees it.
pub struct ThisProcess;

impl Host for ThisProcess {
    fn has_own_settings(&self) -> bool {
        let (Some(account), Some(bundle)) = (self.account(), self.bundle_id()) else { return false };
        let Some((settings, library)) = crate::personal::own_folders(&account.home, &bundle) else { return false };
        let is = |name, own: &Path| std::env::var_os(name).is_some_and(|d| Path::new(&d) == own);
        is("LIGHTCRAFT_CONFIG_DIR", &settings) && is("LIGHTCRAFT_LIBRARY", &library)
    }

    fn macos_major(&self) -> Option<u32> {
        objc2::available!(macos = 27).then_some(27)
    }

    fn bundle_id(&self) -> Option<String> {
        NSBundle::mainBundle().bundleIdentifier().map(|s| s.to_string())
    }

    fn has_usage_description(&self) -> bool {
        NSBundle::mainBundle().objectForInfoDictionaryKey(ns_string!("NSPhotoLibraryUsageDescription")).is_some()
    }

    fn account(&self) -> Option<Account> {
        // SAFETY: both take no arguments, always succeed and touch no memory of ours.
        let (uid, effective) = unsafe { (libc::getuid(), libc::geteuid()) };
        if uid != effective {
            return None;
        }
        // SAFETY: `passwd` is plain data for which all zero bytes (null pointers) are valid.
        let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
        let mut found = std::ptr::null_mut();
        let mut text = vec![0; 16 * 1024];
        // SAFETY: `entry`, `text` and `found` are live and writable for the call, and `text` is as
        // long as stated. On success the entry's strings point into `text`.
        let status = unsafe { libc::getpwuid_r(uid, &mut entry, text.as_mut_ptr(), text.len(), &mut found) };
        if status != 0 || found.is_null() || entry.pw_name.is_null() || entry.pw_dir.is_null() {
            return None;
        }
        // SAFETY: the call succeeded and both are non-null, so they are nul-terminated strings in
        // `text`, which outlives these borrows and is not changed again.
        let (name, home) = unsafe { (CStr::from_ptr(entry.pw_name), CStr::from_ptr(entry.pw_dir)) };
        Some(Account { uid, name: name.to_str().ok()?.to_owned(), home: OsStr::from_bytes(home.to_bytes()).into() })
    }
}
