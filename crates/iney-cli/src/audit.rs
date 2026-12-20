//! Translation catalog auditing powered directly by `iney-i18n`.

use std::io;
use std::path::Path;

use iney_i18n::{AuditReport, Catalog, LocaleId};

/// Loads all JSON/KV locale catalogs from `locales_dir` and audits completeness and ICU
/// placeholder parity against `base_locale`.
pub fn audit_locales_dir(locales_dir: &Path, base_locale: &str) -> io::Result<AuditReport> {
    let mut catalog = Catalog::new(base_locale);
    catalog
        .load_dir(locales_dir)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
    let base = LocaleId::new(base_locale);
    Ok(catalog.audit(&base))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audits_clean_and_incomplete_locale_directories() {
        let base = std::env::temp_dir().join(format!("iney_cli_audit_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).expect("mkdir");
        std::fs::write(
            base.join("en-US.json"),
            r#"{"hello": "Hello {name}", "save": "Save"}"#,
        )
        .expect("en");
        std::fs::write(
            base.join("ru-RU.json"),
            r#"{"hello": "Привет {name}", "save": "Сохранить"}"#,
        )
        .expect("ru");

        let clean = audit_locales_dir(&base, "en-US").expect("audit clean");
        assert!(clean.is_clean());

        // Introduce missing key + placeholder mismatch in ru-RU.
        std::fs::write(base.join("ru-RU.json"), r#"{"hello": "Привет {user}"}"#).expect("ru bad");
        let broken = audit_locales_dir(&base, "en-US").expect("audit broken");
        assert!(!broken.is_clean());
        let _ = std::fs::remove_dir_all(&base);
    }
}
