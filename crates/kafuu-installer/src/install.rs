//! Windows installation, PATH management, Explorer context menu, shortcuts, and uninstall logic.

use std::fs;
use std::path::{Path, PathBuf};

/// Embedded `kafuu.exe` binary built by `kafuu-cli`.
pub const PAYLOAD_EXE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/kafuu_payload.bin"));
/// Embedded application icon (`logo.ico`).
pub const APP_ICON: &[u8] = include_bytes!("../../../assets/logo.ico");
/// Package version inherited from workspace `Cargo.toml`.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// User-configurable options from the GUI installer window.
#[derive(Debug, Clone)]
pub struct InstallOptions {
    pub install_dir: PathBuf,
    pub add_to_path: bool,
    pub add_context_menu: bool,
    pub create_start_menu: bool,
    pub create_desktop_shortcut: bool,
}

impl InstallOptions {
    pub fn default_per_user() -> Self {
        Self {
            install_dir: default_install_dir(),
            add_to_path: true,
            add_context_menu: true,
            create_start_menu: true,
            create_desktop_shortcut: true,
        }
    }
}

/// Default per-user installation directory: `%LOCALAPPDATA%\Programs\KafuuCheck`.
pub fn default_install_dir() -> PathBuf {
    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
        PathBuf::from(local_app_data)
            .join("Programs")
            .join("KafuuCheck")
    } else if let Ok(profile) = std::env::var("USERPROFILE") {
        PathBuf::from(profile)
            .join("AppData")
            .join("Local")
            .join("Programs")
            .join("KafuuCheck")
    } else {
        PathBuf::from(r"C:\KafuuCheck")
    }
}

/// Normalize a Windows path string for case-insensitive PATH comparisons.
pub fn normalize_path_entry(entry: &str) -> String {
    entry
        .trim()
        .trim_matches('"')
        .trim_end_matches(['\\', '/'])
        .to_ascii_lowercase()
}

/// Add `dir` to a semicolon-delimited Windows `PATH` string if not already present.
/// Returns `(new_path, changed)`.
pub fn add_dir_to_path_string(current_path: &str, dir: &str) -> (String, bool) {
    let target_norm = normalize_path_entry(dir);
    if target_norm.is_empty() {
        return (current_path.to_string(), false);
    }

    let mut entries: Vec<&str> = current_path
        .split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();

    if entries
        .iter()
        .any(|existing| normalize_path_entry(existing) == target_norm)
    {
        return (current_path.to_string(), false);
    }

    entries.push(dir.trim());
    (entries.join(";"), true)
}

/// Remove `dir` from a semicolon-delimited Windows `PATH` string.
/// Returns `(new_path, changed)`.
pub fn remove_dir_from_path_string(current_path: &str, dir: &str) -> (String, bool) {
    let target_norm = normalize_path_entry(dir);
    let mut changed = false;
    let kept: Vec<&str> = current_path
        .split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .filter(|existing| {
            let is_match = normalize_path_entry(existing) == target_norm;
            if is_match {
                changed = true;
            }
            !is_match
        })
        .collect();

    (kept.join(";"), changed)
}

#[cfg(windows)]
pub mod win {
    use super::*;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    use windows_sys::Win32::Foundation::{ERROR_SUCCESS, LPARAM, WPARAM};
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegOpenKeyExW, RegQueryValueExW,
        RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_DWORD, REG_EXPAND_SZ,
        REG_OPTION_NON_VOLATILE, REG_SZ,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE,
    };

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const UNINSTALL_SUBKEY: &str =
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall\KafuuCheck";
    const CTX_DIR_SUBKEY: &str = r"Software\Classes\Directory\shell\KafuuCheck";
    const CTX_BG_SUBKEY: &str = r"Software\Classes\Directory\Background\shell\KafuuCheck";
    const ENV_SUBKEY: &str = "Environment";

    pub fn to_wide_null(s: &str) -> Vec<u16> {
        OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    pub fn perform_install<F>(opts: &InstallOptions, mut on_progress: F) -> Result<(), String>
    where
        F: FnMut(u32, &str),
    {
        if PAYLOAD_EXE.is_empty() {
            return Err(
                "This setup binary was built without an embedded kafuu.exe payload.\n\
                 Run `scripts/build-installer.ps1` to build the full installer."
                    .to_string(),
            );
        }

        on_progress(10, "Creating installation directory...");
        fs::create_dir_all(&opts.install_dir).map_err(|e| {
            format!(
                "Failed to create directory '{}': {e}",
                opts.install_dir.display()
            )
        })?;

        let kafuu_exe = opts.install_dir.join("kafuu.exe");
        let kafuucheck_exe = opts.install_dir.join("kafuucheck.exe");
        let icon_path = opts.install_dir.join("logo.ico");
        let uninstall_exe = opts.install_dir.join("uninstall.exe");

        on_progress(30, "Extracting kafuu.exe...");
        write_file_replacing(&kafuu_exe, PAYLOAD_EXE)?;

        on_progress(45, "Creating kafuucheck.exe alias & icon...");
        // Provide kafuucheck.exe alongside kafuu.exe so both command names work.
        write_file_replacing(&kafuucheck_exe, PAYLOAD_EXE)?;
        write_file_replacing(&icon_path, APP_ICON)?;

        on_progress(58, "Installing uninstaller & studio launcher...");
        if let Ok(current_exe) = std::env::current_exe() {
            let same_file = current_exe
                .canonicalize()
                .ok()
                .zip(uninstall_exe.canonicalize().ok())
                .is_some_and(|(a, b)| a == b);
            if !same_file {
                fs::copy(&current_exe, &uninstall_exe).map_err(|e| {
                    format!(
                        "Failed to copy uninstaller to '{}': {e}",
                        uninstall_exe.display()
                    )
                })?;
            }
        }

        let install_dir_str = opts.install_dir.to_string_lossy().to_string();

        if opts.add_to_path {
            on_progress(70, "Adding KafuuCheck to User PATH...");
            add_to_user_path(&install_dir_str)?;
        }

        if opts.add_context_menu {
            on_progress(80, "Registering Explorer right-click menu...");
            register_context_menu(&kafuu_exe, &icon_path)?;
        }

        if opts.create_start_menu || opts.create_desktop_shortcut {
            on_progress(88, "Creating Windows shortcuts...");
            create_shortcuts(
                &uninstall_exe,
                &icon_path,
                &opts.install_dir,
                opts.create_start_menu,
                opts.create_desktop_shortcut,
            )?;
        }

        on_progress(95, "Registering in Windows Installed Apps...");
        let total_kb = ((PAYLOAD_EXE.len() * 2 + APP_ICON.len()) / 1024).max(1) as u32;
        register_uninstall_entry(&opts.install_dir, &uninstall_exe, &icon_path, total_kb)?;

        on_progress(100, "KafuuCheck installed successfully!");
        Ok(())
    }

    pub fn perform_uninstall<F>(install_dir: &Path, mut on_progress: F) -> Result<(), String>
    where
        F: FnMut(u32, &str),
    {
        let install_dir_str = install_dir.to_string_lossy().to_string();

        on_progress(20, "Removing Explorer right-click menu...");
        let _ = delete_hkcu_tree(CTX_DIR_SUBKEY);
        let _ = delete_hkcu_tree(CTX_BG_SUBKEY);

        on_progress(40, "Removing KafuuCheck from User PATH...");
        let _ = remove_from_user_path(&install_dir_str);

        on_progress(60, "Removing Desktop & Start Menu shortcuts...");
        remove_shortcuts();

        on_progress(75, "Removing Windows Installed Apps entry...");
        let _ = delete_hkcu_tree(UNINSTALL_SUBKEY);

        on_progress(90, "Removing installed files...");
        for name in ["kafuu.exe", "kafuucheck.exe", "logo.ico"] {
            let p = install_dir.join(name);
            if p.exists() {
                let _ = fs::remove_file(&p);
            }
        }

        // Schedule self-deletion of uninstall.exe and the install directory after this process exits.
        schedule_self_cleanup(install_dir);

        on_progress(100, "KafuuCheck has been uninstalled.");
        Ok(())
    }

    /// Launch `kafuu.exe serve --workspace <dir>` in a new console window so users can see logs and Ctrl+C cleanly.
    pub fn launch_studio_for_folder(
        install_dir: &Path,
        workspace_dir: &Path,
    ) -> Result<(), String> {
        let kafuu_exe = install_dir.join("kafuu.exe");
        if !kafuu_exe.is_file() {
            return Err(format!(
                "Could not find kafuu.exe at '{}'",
                kafuu_exe.display()
            ));
        }

        Command::new(&kafuu_exe)
            .args(["serve", "--workspace", &workspace_dir.to_string_lossy()])
            .current_dir(workspace_dir)
            .spawn()
            .map_err(|e| format!("Failed to launch KafuuCheck Studio: {e}"))?;

        Ok(())
    }

    /// Look up the previously installed location from the Uninstall registry key, if any.
    pub fn detect_installed_dir() -> Option<PathBuf> {
        read_hkcu_string(UNINSTALL_SUBKEY, "InstallLocation")
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
    }

    fn write_file_replacing(path: &Path, bytes: &[u8]) -> Result<(), String> {
        fs::write(path, bytes).map_err(|e| {
            format!(
                "Failed to write '{}' (close any running KafuuCheck processes and retry): {e}",
                path.display()
            )
        })
    }

    fn add_to_user_path(dir: &str) -> Result<(), String> {
        let current = read_hkcu_string(ENV_SUBKEY, "Path").unwrap_or_default();
        let (updated, changed) = add_dir_to_path_string(&current, dir);
        if changed {
            write_hkcu_expand_string(ENV_SUBKEY, "Path", &updated)?;
            broadcast_environment_change();
        }
        Ok(())
    }

    fn remove_from_user_path(dir: &str) -> Result<(), String> {
        let current = read_hkcu_string(ENV_SUBKEY, "Path").unwrap_or_default();
        let (updated, changed) = remove_dir_from_path_string(&current, dir);
        if changed {
            write_hkcu_expand_string(ENV_SUBKEY, "Path", &updated)?;
            broadcast_environment_change();
        }
        Ok(())
    }

    fn register_context_menu(kafuu_exe: &Path, icon_path: &Path) -> Result<(), String> {
        let label = "Open in KafuuCheck Studio";
        let icon_str = icon_path.to_string_lossy().to_string();
        let dir_cmd = format!("\"{}\" serve --workspace \"%1\"", kafuu_exe.display());
        let bg_cmd = format!("\"{}\" serve --workspace \"%V\"", kafuu_exe.display());

        write_hkcu_string(CTX_DIR_SUBKEY, "", label)?;
        write_hkcu_string(CTX_DIR_SUBKEY, "Icon", &icon_str)?;
        write_hkcu_string(&format!(r"{CTX_DIR_SUBKEY}\command"), "", &dir_cmd)?;

        write_hkcu_string(CTX_BG_SUBKEY, "", label)?;
        write_hkcu_string(CTX_BG_SUBKEY, "Icon", &icon_str)?;
        write_hkcu_string(&format!(r"{CTX_BG_SUBKEY}\command"), "", &bg_cmd)?;
        Ok(())
    }

    fn register_uninstall_entry(
        install_dir: &Path,
        uninstall_exe: &Path,
        icon_path: &Path,
        estimated_size_kb: u32,
    ) -> Result<(), String> {
        let uninstall_cmd = format!("\"{}\" --uninstall", uninstall_exe.display());
        write_hkcu_string(UNINSTALL_SUBKEY, "DisplayName", "KafuuCheck")?;
        write_hkcu_string(UNINSTALL_SUBKEY, "DisplayVersion", APP_VERSION)?;
        write_hkcu_string(UNINSTALL_SUBKEY, "Publisher", "KafuuCheck Contributors")?;
        write_hkcu_string(
            UNINSTALL_SUBKEY,
            "InstallLocation",
            &install_dir.to_string_lossy(),
        )?;
        write_hkcu_string(UNINSTALL_SUBKEY, "UninstallString", &uninstall_cmd)?;
        write_hkcu_string(
            UNINSTALL_SUBKEY,
            "DisplayIcon",
            &icon_path.to_string_lossy(),
        )?;
        write_hkcu_string(
            UNINSTALL_SUBKEY,
            "URLInfoAbout",
            "https://github.com/AYoob200/KafuuCheck",
        )?;
        write_hkcu_dword(UNINSTALL_SUBKEY, "NoModify", 1)?;
        write_hkcu_dword(UNINSTALL_SUBKEY, "NoRepair", 1)?;
        write_hkcu_dword(UNINSTALL_SUBKEY, "EstimatedSize", estimated_size_kb)?;
        Ok(())
    }

    fn create_shortcuts(
        launcher_exe: &Path,
        icon_path: &Path,
        install_dir: &Path,
        start_menu: bool,
        desktop: bool,
    ) -> Result<(), String> {
        if start_menu {
            if let Some(dir) = start_menu_folder() {
                fs::create_dir_all(&dir)
                    .map_err(|e| format!("Failed to create Start Menu folder: {e}"))?;
                create_lnk(
                    &dir.join("KafuuCheck Studio.lnk"),
                    launcher_exe,
                    "--launch",
                    install_dir,
                    icon_path,
                    "Open a backend workspace in KafuuCheck Studio",
                )?;
                create_lnk(
                    &dir.join("Uninstall KafuuCheck.lnk"),
                    launcher_exe,
                    "--uninstall",
                    install_dir,
                    icon_path,
                    "Uninstall KafuuCheck from this computer",
                )?;
            }
        }

        if desktop {
            if let Some(desk) = desktop_folder() {
                create_lnk(
                    &desk.join("KafuuCheck Studio.lnk"),
                    launcher_exe,
                    "--launch",
                    install_dir,
                    icon_path,
                    "Open a backend workspace in KafuuCheck Studio",
                )?;
            }
        }

        Ok(())
    }

    fn remove_shortcuts() {
        if let Some(dir) = start_menu_folder() {
            let _ = fs::remove_dir_all(&dir);
        }
        if let Some(desk) = desktop_folder() {
            let _ = fs::remove_file(desk.join("KafuuCheck Studio.lnk"));
        }
    }

    fn start_menu_folder() -> Option<PathBuf> {
        std::env::var("APPDATA").ok().map(|appdata| {
            PathBuf::from(appdata)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs")
                .join("KafuuCheck")
        })
    }

    fn desktop_folder() -> Option<PathBuf> {
        std::env::var("USERPROFILE")
            .ok()
            .map(|profile| PathBuf::from(profile).join("Desktop"))
    }

    fn escape_ps_single_quoted(s: &str) -> String {
        s.replace('\'', "''")
    }

    fn create_lnk(
        lnk_path: &Path,
        target_exe: &Path,
        arguments: &str,
        working_dir: &Path,
        icon_path: &Path,
        description: &str,
    ) -> Result<(), String> {
        let script = format!(
            "$ws = New-Object -ComObject WScript.Shell; \
             $s = $ws.CreateShortcut('{}'); \
             $s.TargetPath = '{}'; \
             $s.Arguments = '{}'; \
             $s.WorkingDirectory = '{}'; \
             $s.IconLocation = '{}'; \
             $s.Description = '{}'; \
             $s.Save()",
            escape_ps_single_quoted(&lnk_path.to_string_lossy()),
            escape_ps_single_quoted(&target_exe.to_string_lossy()),
            escape_ps_single_quoted(arguments),
            escape_ps_single_quoted(&working_dir.to_string_lossy()),
            escape_ps_single_quoted(&icon_path.to_string_lossy()),
            escape_ps_single_quoted(description),
        );

        let output = Command::new("powershell")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                &script,
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| format!("Failed to invoke PowerShell to create shortcut: {e}"))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!("Shortcut creation failed: {}", stderr.trim()));
        }
        Ok(())
    }

    fn schedule_self_cleanup(install_dir: &Path) {
        let dir_str = install_dir.to_string_lossy().replace('"', "");
        let cmd_str = format!("ping 127.0.0.1 -n 3 > nul & rmdir /s /q \"{dir_str}\"");
        let _ = Command::new("cmd")
            .args(["/C", &cmd_str])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }

    fn broadcast_environment_change() {
        let env_wide = to_wide_null("Environment");
        let mut result: usize = 0;
        unsafe {
            SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                0 as WPARAM,
                env_wide.as_ptr() as LPARAM,
                SMTO_ABORTIFHUNG,
                3000,
                &mut result,
            );
        }
    }

    fn read_hkcu_string(subkey: &str, value_name: &str) -> Option<String> {
        let subkey_w = to_wide_null(subkey);
        let name_w = to_wide_null(value_name);
        let mut hkey: HKEY = std::ptr::null_mut();
        let status =
            unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey_w.as_ptr(), 0, KEY_READ, &mut hkey) };
        if status != ERROR_SUCCESS {
            return None;
        }

        let mut value_type: u32 = 0;
        let mut byte_len: u32 = 0;
        let q1 = unsafe {
            RegQueryValueExW(
                hkey,
                name_w.as_ptr(),
                std::ptr::null(),
                &mut value_type,
                std::ptr::null_mut(),
                &mut byte_len,
            )
        };
        if q1 != ERROR_SUCCESS || byte_len == 0 {
            unsafe {
                RegCloseKey(hkey);
            }
            return None;
        }

        let mut buf: Vec<u16> = vec![0; (byte_len as usize).div_ceil(2)];
        let q2 = unsafe {
            RegQueryValueExW(
                hkey,
                name_w.as_ptr(),
                std::ptr::null(),
                &mut value_type,
                buf.as_mut_ptr() as *mut u8,
                &mut byte_len,
            )
        };
        unsafe {
            RegCloseKey(hkey);
        }
        if q2 != ERROR_SUCCESS {
            return None;
        }

        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..end]))
    }

    fn write_hkcu_string(subkey: &str, value_name: &str, data: &str) -> Result<(), String> {
        write_hkcu_reg_str(subkey, value_name, data, REG_SZ)
    }

    fn write_hkcu_expand_string(subkey: &str, value_name: &str, data: &str) -> Result<(), String> {
        write_hkcu_reg_str(subkey, value_name, data, REG_EXPAND_SZ)
    }

    fn write_hkcu_reg_str(
        subkey: &str,
        value_name: &str,
        data: &str,
        reg_type: u32,
    ) -> Result<(), String> {
        let subkey_w = to_wide_null(subkey);
        let name_w = to_wide_null(value_name);
        let data_w = to_wide_null(data);
        let mut hkey: HKEY = std::ptr::null_mut();
        let status = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                subkey_w.as_ptr(),
                0,
                std::ptr::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_WRITE,
                std::ptr::null(),
                &mut hkey,
                std::ptr::null_mut(),
            )
        };
        if status != ERROR_SUCCESS {
            return Err(format!(
                "Failed to open registry key '{subkey}' (code {status})"
            ));
        }

        let byte_len = (data_w.len() * 2) as u32;
        let set_status = unsafe {
            RegSetValueExW(
                hkey,
                name_w.as_ptr(),
                0,
                reg_type,
                data_w.as_ptr() as *const u8,
                byte_len,
            )
        };
        unsafe {
            RegCloseKey(hkey);
        }
        if set_status != ERROR_SUCCESS {
            return Err(format!(
                "Failed to write registry value '{subkey}\\{value_name}' (code {set_status})"
            ));
        }
        Ok(())
    }

    fn write_hkcu_dword(subkey: &str, value_name: &str, value: u32) -> Result<(), String> {
        let subkey_w = to_wide_null(subkey);
        let name_w = to_wide_null(value_name);
        let mut hkey: HKEY = std::ptr::null_mut();
        let status = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                subkey_w.as_ptr(),
                0,
                std::ptr::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_WRITE,
                std::ptr::null(),
                &mut hkey,
                std::ptr::null_mut(),
            )
        };
        if status != ERROR_SUCCESS {
            return Err(format!(
                "Failed to open registry key '{subkey}' (code {status})"
            ));
        }

        let set_status = unsafe {
            RegSetValueExW(
                hkey,
                name_w.as_ptr(),
                0,
                REG_DWORD,
                (&value as *const u32) as *const u8,
                std::mem::size_of::<u32>() as u32,
            )
        };
        unsafe {
            RegCloseKey(hkey);
        }
        if set_status != ERROR_SUCCESS {
            return Err(format!(
                "Failed to write registry DWORD '{subkey}\\{value_name}' (code {set_status})"
            ));
        }
        Ok(())
    }

    fn delete_hkcu_tree(subkey: &str) -> Result<(), String> {
        let subkey_w = to_wide_null(subkey);
        let status = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, subkey_w.as_ptr()) };
        if status == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(format!(
                "Failed to delete registry key '{subkey}' (code {status})"
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_add_is_case_insensitive_and_deduplicated() {
        let initial = r"C:\Users\Dev\bin;C:\Tools\KafuuCheck\";
        let (res, changed) = add_dir_to_path_string(initial, r"c:\tools\kafuucheck");
        assert!(!changed);
        assert_eq!(res, initial);

        let (res2, changed2) = add_dir_to_path_string(initial, r"C:\Users\Dev\Programs\KafuuCheck");
        assert!(changed2);
        assert!(res2.ends_with(r";C:\Users\Dev\Programs\KafuuCheck"));
    }

    #[test]
    fn path_remove_strips_matching_entries() {
        let initial =
            r"C:\Windows\System32;C:\Users\Dev\AppData\Local\Programs\KafuuCheck\;C:\Tools";
        let (res, changed) =
            remove_dir_from_path_string(initial, r"c:\users\dev\appdata\local\programs\kafuucheck");
        assert!(changed);
        assert_eq!(res, r"C:\Windows\System32;C:\Tools");
    }
}
