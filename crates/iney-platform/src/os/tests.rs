use std::io;
use std::path::PathBuf;

use crate::{Key, Modifiers};

use super::{
    DesktopIntegrationSpec, FileAssociation, HotkeyId, HotkeySpec, MenuActionId, MenuBar,
    MenuShortcut, NativeMenu, UrlSchemeRegistration,
};

#[test]
fn menu_bar_builder_formats_shortcuts_and_resolves_nested_actions() {
    let save_id = MenuActionId(1);
    let dark_id = MenuActionId(2);
    let bar = MenuBar::new().menu(
        NativeMenu::new("File")
            .action(
                save_id,
                "Save",
                Some(MenuShortcut::ctrl(Key::Character('s'))),
            )
            .separator()
            .submenu(NativeMenu::new("Appearance").check(dark_id, "Dark Mode", true)),
    );

    assert_eq!(bar.find_action_label(save_id), Some("Save"));
    assert_eq!(bar.find_action_label(dark_id), Some("Dark Mode"));
    assert_eq!(bar.find_action_label(MenuActionId(99)), None);
    assert_eq!(
        MenuShortcut::ctrl(Key::Character('s')).format_label(),
        "Ctrl+S"
    );
}

#[test]
fn hotkey_spec_validation_requires_modifier_or_function_key() {
    let bare_letter = HotkeySpec {
        id: HotkeyId(1),
        key: Key::Character('k'),
        modifiers: Modifiers::default(),
    };
    assert!(bare_letter.validate().is_err());

    let ctrl_k = HotkeySpec {
        id: HotkeyId(2),
        key: Key::Character('k'),
        modifiers: Modifiers {
            ctrl: true,
            shift: true,
            ..Modifiers::default()
        },
    };
    let (mods, vk) = ctrl_k.to_win32_vk_and_mods().expect("valid hotkey");
    assert!(ctrl_k.validate().is_ok());
    assert_eq!(vk, u32::from('K'));
    assert_ne!(mods & 0x0002, 0); // MOD_CONTROL
    assert_ne!(mods & 0x0004, 0); // MOD_SHIFT

    let f12 = HotkeySpec {
        id: HotkeyId(3),
        key: Key::F(12),
        modifiers: Modifiers::default(),
    };
    assert!(f12.validate().is_ok());
}

#[test]
fn desktop_integration_generates_escaped_freedesktop_and_win32_plans_and_blocks_injections() {
    let spec = DesktopIntegrationSpec {
        app_id: String::from("dev.example.notes"),
        app_name: String::from("Iney Notes"),
        executable: PathBuf::from("/opt/My Apps/iney-notes"),
        icon: Some(String::from("dev.example.notes")),
        categories: vec![String::from("Utility"), String::from("Office")],
        file_associations: vec![FileAssociation {
            extension: String::from(".inote"),
            mime_type: String::from("application/x-iney-note"),
            description: String::from("Iney Note Document"),
        }],
        url_schemes: vec![UrlSchemeRegistration {
            scheme: String::from("ineynote"),
            description: String::from("Iney Note Link"),
        }],
    };

    let desktop = spec
        .render_freedesktop_desktop_entry()
        .expect("render desktop");
    assert!(desktop.contains("Name=Iney Notes\n"));
    assert!(desktop.contains("Exec=\"/opt/My Apps/iney-notes\" %u\n"));
    assert!(desktop.contains("MimeType=application/x-iney-note;x-scheme-handler/ineynote;\n"));

    // Install into temp dir and verify mimeapps.list preserves unrelated entries.
    let tmp = std::env::temp_dir().join(format!("iney_os_integration_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let apps_dir = tmp.join("applications");
    let mimeapps = tmp.join("mimeapps.list");
    std::fs::create_dir_all(&tmp).expect("mkdir");
    std::fs::write(
        &mimeapps,
        "[Default Applications]\ntext/plain=org.kde.kate.desktop\n",
    )
    .expect("seed mimeapps");

    let written = spec
        .install_freedesktop_in_dir(&apps_dir, Some(&mimeapps))
        .expect("install desktop");
    assert!(written.exists());
    let merged = std::fs::read_to_string(&mimeapps).expect("read mimeapps");
    assert!(merged.contains("text/plain=org.kde.kate.desktop"));
    assert!(merged.contains("application/x-iney-note=dev.example.notes.desktop"));
    assert!(merged.contains("x-scheme-handler/ineynote=dev.example.notes.desktop"));
    let _ = std::fs::remove_dir_all(&tmp);

    // Verify Windows HKCU registry plan.
    let reg = spec
        .plan_windows_registry_entries()
        .expect("win32 reg plan");
    assert!(reg.iter().any(|(k, v, d)| {
        k == "Software\\Classes\\ineynote" && v == "URL Protocol" && d.is_empty()
    }));
    assert!(
        reg.iter()
            .any(|(k, _, d)| { k == "Software\\Classes\\.inote" && d == "Iney.dev.example.notes" })
    );

    // Security checks: reject INI newline injection, path traversal app_id, and reserved URI schemes!
    let mut bad_newline = spec.clone();
    bad_newline.app_name = String::from("Evil\nExec=/bin/sh");
    assert!(bad_newline.validate().is_err());

    let mut bad_app_id = spec.clone();
    bad_app_id.app_id = String::from("../etc/evil");
    assert!(bad_app_id.validate().is_err());

    let mut hijack_https = spec;
    hijack_https.url_schemes[0].scheme = String::from("https");
    assert_eq!(
        hijack_https
            .validate()
            .expect_err("must reject https")
            .kind(),
        io::ErrorKind::PermissionDenied
    );
}

#[test]
fn desktop_exec_escaping_and_windows_command_validation_block_special_chars() {
    let base = DesktopIntegrationSpec {
        app_id: String::from("dev.example.notes"),
        app_name: String::from("Iney Notes"),
        executable: PathBuf::from(r#"/opt/a$b`c"d\e%f/notes"#),
        icon: None,
        categories: Vec::new(),
        file_associations: Vec::new(),
        url_schemes: vec![UrlSchemeRegistration {
            scheme: String::from("ineynote"),
            description: String::from("Iney Note Link"),
        }],
    };

    // Freedesktop Desktop Entry Spec 1.5 requires double-backslash escaping for `"`, `` ` ``,
    // `$`, and `\` inside quoted `Exec=` arguments because string unescaping runs first.
    let desktop = base
        .render_freedesktop_desktop_entry()
        .expect("render desktop");
    assert!(desktop.contains("Exec=\"/opt/a\\\\$b\\\\`c\\\\\"d\\\\\\\\e%%f/notes\" %u\n"));

    // Windows registry command planner rejects embedded quotes and trailing backslashes.
    assert_eq!(
        base.plan_windows_registry_entries()
            .expect_err("must reject embedded quote")
            .kind(),
        io::ErrorKind::InvalidInput
    );

    let mut trailing_slash = base.clone();
    trailing_slash.executable = PathBuf::from(r"C:\Apps\Iney\");
    assert_eq!(
        trailing_slash
            .plan_windows_registry_entries()
            .expect_err("must reject trailing backslash")
            .kind(),
        io::ErrorKind::InvalidInput
    );

    // Leading/trailing dots in app_id and Unicode line separators in app_name are rejected.
    let mut dot_id = base.clone();
    dot_id.app_id = String::from(".hidden");
    assert!(dot_id.validate().is_err());

    let mut unicode_ls = base;
    unicode_ls.app_name = String::from("Notes\u{2028}Exec=/bin/sh");
    assert!(unicode_ls.validate().is_err());
}
