//! File associations & deep-link URL scheme registration (Freedesktop `.desktop` /
//! `mimeapps.list` on Linux and per-user `HKCU\Software\Classes` registry entries on Windows).

use std::fmt::Write as _;
use std::io;
use std::path::{Path, PathBuf};

/// File extension / MIME association for desktop shell integration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileAssociation {
    /// File extension without or with leading dot (e.g. `".ineynote"` or `"ineynote"`).
    pub extension: String,
    /// MIME type (e.g. `"application/x-iney-note"`).
    pub mime_type: String,
    /// Human-readable file type description.
    pub description: String,
}

/// Custom deep-link URI scheme registration (e.g. `"myapp"` -> `myapp://...`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UrlSchemeRegistration {
    pub scheme: String,
    pub description: String,
}

/// Complete desktop integration manifest for Freedesktop `.desktop` + `mimeapps.list` (Linux)
/// and per-user `HKCU\Software\Classes` registry registration (Windows).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopIntegrationSpec {
    pub app_id: String,
    pub app_name: String,
    pub executable: PathBuf,
    pub icon: Option<String>,
    pub categories: Vec<String>,
    pub file_associations: Vec<FileAssociation>,
    pub url_schemes: Vec<UrlSchemeRegistration>,
}

/// System-reserved URI schemes that applications must never hijack.
const FORBIDDEN_URL_SCHEMES: &[&str] = &[
    "file",
    "http",
    "https",
    "javascript",
    "data",
    "vbscript",
    "cmd",
    "ms-msdt",
    "search-ms",
    "mailto",
];

fn has_control_chars(s: &str) -> bool {
    s.chars()
        .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}

fn validate_app_id(app_id: &str) -> io::Result<()> {
    if app_id.is_empty()
        || app_id.len() > 128
        || app_id.starts_with('.')
        || app_id.ends_with('.')
        || app_id.contains("..")
        || !app_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid app_id '{app_id}': must be reverse-DNS ASCII [A-Za-z0-9._-]"),
        ));
    }
    Ok(())
}

fn normalize_extension(raw: &str) -> io::Result<String> {
    let ext = raw.strip_prefix('.').unwrap_or(raw);
    if ext.is_empty() || ext.len() > 16 || !ext.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid file extension '{raw}': expected 1..=16 ASCII alphanumerics"),
        ));
    }
    Ok(format!(".{}", ext.to_ascii_lowercase()))
}

fn validate_mime_type(mime: &str) -> io::Result<()> {
    let Some((major, minor)) = mime.split_once('/') else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid MIME type '{mime}': expected 'type/subtype'"),
        ));
    };
    let valid_part = |p: &str| {
        !p.is_empty()
            && p.len() <= 64
            && p.bytes().all(|b| {
                b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'+' | b'-')
            })
    };
    if !valid_part(major) || !valid_part(minor) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid MIME type '{mime}'"),
        ));
    }
    Ok(())
}

fn validate_url_scheme(scheme: &str) -> io::Result<String> {
    let lower = scheme.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    if bytes.is_empty()
        || bytes.len() > 32
        || !bytes[0].is_ascii_lowercase()
        || !bytes[1..].iter().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.')
        })
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid RFC 3986 URL scheme '{scheme}'"),
        ));
    }
    if FORBIDDEN_URL_SCHEMES.contains(&lower.as_str()) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("refusing to register reserved OS URI scheme '{lower}'"),
        ));
    }
    Ok(lower)
}

/// Escapes an executable path for Freedesktop `Exec=` according to the Desktop Entry Spec.
///
/// Desktop Entry string values undergo general backslash unescaping before `Exec=` quoting is
/// parsed, so reserved characters inside double quotes (`"`, `` ` ``, `$`, `\`) require doubled
/// backslashes (`\\"`, `` \\` ``, `\\$`, `\\\\`), while `%` is escaped as `%%`.
fn escape_desktop_exec_arg(arg: &str) -> String {
    let mut out = String::with_capacity(arg.len() + 4);
    out.push('"');
    for ch in arg.chars() {
        match ch {
            '"' | '`' | '$' => {
                out.push_str(r"\\");
                out.push(ch);
            }
            '\\' => out.push_str(r"\\\\"),
            '%' => out.push_str("%%"),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

impl DesktopIntegrationSpec {
    /// Strictly validates all identifiers, paths, MIME types, file extensions, and URI schemes
    /// against control-character, path-traversal, and reserved-scheme injection.
    pub fn validate(&self) -> io::Result<()> {
        validate_app_id(&self.app_id)?;
        if self.app_name.is_empty() || has_control_chars(&self.app_name) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid app_name: must be non-empty without control characters",
            ));
        }
        let exe_str = self.executable.to_str().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "executable path must be valid UTF-8",
            )
        })?;
        if exe_str.is_empty() || has_control_chars(exe_str) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid executable path",
            ));
        }
        if let Some(ref icon) = self.icon
            && (icon.is_empty() || has_control_chars(icon))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid icon value",
            ));
        }
        for cat in &self.categories {
            if cat.is_empty() || has_control_chars(cat) || cat.contains(';') {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("invalid desktop category '{cat}'"),
                ));
            }
        }
        for fa in &self.file_associations {
            let _ = normalize_extension(&fa.extension)?;
            validate_mime_type(&fa.mime_type)?;
            if fa.description.is_empty() || has_control_chars(&fa.description) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "invalid file association description",
                ));
            }
        }
        for url in &self.url_schemes {
            let _ = validate_url_scheme(&url.scheme)?;
            if url.description.is_empty() || has_control_chars(&url.description) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "invalid URL scheme description",
                ));
            }
        }
        Ok(())
    }

    /// Renders a Freedesktop Desktop Entry `.desktop` file registering MIME types & URI schemes.
    pub fn render_freedesktop_desktop_entry(&self) -> io::Result<String> {
        self.validate()?;
        let exe = self.executable.to_str().expect("validated utf-8");
        let mut out = String::with_capacity(512);
        out.push_str("[Desktop Entry]\n");
        out.push_str("Type=Application\n");
        out.push_str("Version=1.5\n");
        let _ = writeln!(out, "Name={}", self.app_name);
        let _ = writeln!(out, "Exec={} %u", escape_desktop_exec_arg(exe));
        let _ = writeln!(out, "StartupWMClass={}", self.app_id);
        if let Some(ref icon) = self.icon {
            let _ = writeln!(out, "Icon={icon}");
        }
        if !self.categories.is_empty() {
            let _ = writeln!(out, "Categories={};", self.categories.join(";"));
        }
        let mimes = self.all_freedesktop_mimes()?;
        if !mimes.is_empty() {
            let _ = writeln!(out, "MimeType={};", mimes.join(";"));
        }
        out.push_str("Terminal=false\n");
        Ok(out)
    }

    fn all_freedesktop_mimes(&self) -> io::Result<Vec<String>> {
        let mut mimes = Vec::with_capacity(self.file_associations.len() + self.url_schemes.len());
        for fa in &self.file_associations {
            validate_mime_type(&fa.mime_type)?;
            mimes.push(fa.mime_type.clone());
        }
        for url in &self.url_schemes {
            let scheme = validate_url_scheme(&url.scheme)?;
            mimes.push(format!("x-scheme-handler/{scheme}"));
        }
        Ok(mimes)
    }

    /// Writes `<app_id>.desktop` into `applications_dir` and updates `mimeapps.list` in
    /// `mimeapps_path` (if provided) without clobbering unrelated application associations.
    pub fn install_freedesktop_in_dir(
        &self,
        applications_dir: &Path,
        mimeapps_path: Option<&Path>,
    ) -> io::Result<PathBuf> {
        let content = self.render_freedesktop_desktop_entry()?;
        std::fs::create_dir_all(applications_dir)?;
        let desktop_filename = format!("{}.desktop", self.app_id);
        let desktop_path = applications_dir.join(&desktop_filename);
        std::fs::write(&desktop_path, content)?;

        if let Some(mimeapps) = mimeapps_path {
            let mimes = self.all_freedesktop_mimes()?;
            if !mimes.is_empty() {
                if let Some(parent) = mimeapps.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let existing = std::fs::read_to_string(mimeapps).unwrap_or_default();
                let updated = merge_mimeapps_list(&existing, &desktop_filename, &mimes);
                std::fs::write(mimeapps, updated)?;
            }
        }
        Ok(desktop_path)
    }

    /// Plans the exact Windows `HKCU\Software\Classes` `(subkey, value_name, value_data)` entries
    /// for file associations and deep-link URI schemes (zero admin UAC required).
    pub fn plan_windows_registry_entries(&self) -> io::Result<Vec<(String, String, String)>> {
        self.validate()?;
        let exe = self.executable.to_str().expect("validated utf-8");
        if exe.contains('"') || exe.ends_with('\\') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Windows executable path must not contain quotes or end with a backslash",
            ));
        }
        let open_cmd = format!("\"{exe}\" \"%1\"");
        let prog_id = format!("Iney.{}", self.app_id);
        let mut entries = Vec::new();

        if !self.file_associations.is_empty() {
            entries.push((
                format!("Software\\Classes\\{prog_id}"),
                String::new(),
                self.app_name.clone(),
            ));
            entries.push((
                format!("Software\\Classes\\{prog_id}\\shell\\open\\command"),
                String::new(),
                open_cmd.clone(),
            ));
            for fa in &self.file_associations {
                let ext = normalize_extension(&fa.extension)?;
                entries.push((
                    format!("Software\\Classes\\{ext}"),
                    String::new(),
                    prog_id.clone(),
                ));
                entries.push((
                    format!("Software\\Classes\\{ext}"),
                    String::from("Content Type"),
                    fa.mime_type.clone(),
                ));
            }
        }

        for url in &self.url_schemes {
            let scheme = validate_url_scheme(&url.scheme)?;
            entries.push((
                format!("Software\\Classes\\{scheme}"),
                String::new(),
                format!("URL:{}", url.description),
            ));
            entries.push((
                format!("Software\\Classes\\{scheme}"),
                String::from("URL Protocol"),
                String::new(),
            ));
            entries.push((
                format!("Software\\Classes\\{scheme}\\shell\\open\\command"),
                String::new(),
                open_cmd.clone(),
            ));
        }

        Ok(entries)
    }

    /// Writes per-user Windows `HKCU\Software\Classes` entries for all configured file
    /// associations and deep-link URL schemes via `advapi32.dll` (no UAC elevation required).
    #[cfg(target_os = "windows")]
    pub fn install_windows_hkcu(&self) -> io::Result<()> {
        use std::ptr;

        use crate::windows::keys::to_wide_null;
        use crate::windows::sys::{
            HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_SZ, RegCloseKey, RegCreateKeyExW,
            RegSetValueExW,
        };

        let entries = self.plan_windows_registry_entries()?;
        for (subkey, value_name, value_data) in entries {
            let subkey_w = to_wide_null(&subkey);
            let mut hkey: HKEY = 0;
            // SAFETY: creating/opening per-user HKCU subkey with valid UTF-16 path.
            let rc = unsafe {
                RegCreateKeyExW(
                    HKEY_CURRENT_USER,
                    subkey_w.as_ptr(),
                    0,
                    ptr::null(),
                    0,
                    KEY_WRITE,
                    ptr::null(),
                    &raw mut hkey,
                    ptr::null_mut(),
                )
            };
            if rc != 0 {
                return Err(io::Error::from_raw_os_error(rc));
            }

            let val_name_w = (!value_name.is_empty()).then(|| to_wide_null(&value_name));
            let val_name_ptr = val_name_w.as_ref().map_or(ptr::null(), Vec::as_ptr);
            let data_w = to_wide_null(&value_data);
            let data_bytes = (data_w.len() * size_of::<u16>()) as u32;
            // SAFETY: writing NUL-terminated UTF-16 REG_SZ value to live opened registry key.
            let set_rc = unsafe {
                RegSetValueExW(
                    hkey,
                    val_name_ptr,
                    0,
                    REG_SZ,
                    data_w.as_ptr().cast::<u8>(),
                    data_bytes,
                )
            };
            // SAFETY: always closing opened registry handle.
            unsafe {
                let _ = RegCloseKey(hkey);
            }
            if set_rc != 0 {
                return Err(io::Error::from_raw_os_error(set_rc));
            }
        }
        Ok(())
    }
}

/// Merges `(mime -> desktop_file)` defaults into a Freedesktop `[Default Applications]` section.
fn merge_mimeapps_list(existing: &str, desktop_file: &str, mimes: &[String]) -> String {
    let mut sections: Vec<(String, Vec<(String, String)>)> = Vec::new();
    let mut current_sec = String::new();

    for raw_line in existing.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            line.clone_into(&mut current_sec);
            if !sections.iter().any(|(s, _)| s == &current_sec) {
                sections.push((current_sec.clone(), Vec::new()));
            }
        } else if let Some((k, v)) = line.split_once('=')
            && !current_sec.is_empty()
            && let Some((_, entries)) = sections.iter_mut().find(|(s, _)| s == &current_sec)
        {
            let key = k.trim().to_owned();
            let val = v.trim().to_owned();
            if let Some(existing_entry) = entries.iter_mut().find(|(ek, _)| ek == &key) {
                existing_entry.1 = val;
            } else {
                entries.push((key, val));
            }
        }
    }

    let default_header = String::from("[Default Applications]");
    let idx = if let Some(pos) = sections.iter().position(|(s, _)| s == &default_header) {
        pos
    } else {
        sections.push((default_header, Vec::new()));
        sections.len() - 1
    };

    for mime in mimes {
        let entries = &mut sections[idx].1;
        if let Some(entry) = entries.iter_mut().find(|(k, _)| k == mime) {
            desktop_file.clone_into(&mut entry.1);
        } else {
            entries.push((mime.clone(), desktop_file.to_owned()));
        }
    }

    let mut out = String::new();
    for (sec, entries) in sections {
        let _ = writeln!(out, "{sec}");
        for (k, v) in entries {
            let _ = writeln!(out, "{k}={v}");
        }
        out.push('\n');
    }
    out
}
