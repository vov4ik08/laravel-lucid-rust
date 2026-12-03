//! Embedded translation catalogs for individual services.

use laravel::embed::Embedded;
use serde_json::Value;

/// A service's translation files with a fallback locale.
pub struct Catalog {
    files: Embedded,
    fallback: &'static str,
}

impl Catalog {
    pub const fn new(files: Embedded, fallback: &'static str) -> Self {
        Self { files, fallback }
    }

    /// Look up a dotted key such as `messages.order.created` in a service catalog.
    ///
    /// The group is stored in `<locale>/messages.json`. A missing key falls back to
    /// the catalog's default locale. Invalid JSON is returned to the caller.
    pub fn get(&self, locale: &str, key: &str) -> serde_json::Result<Option<String>> {
        let Some((group, key)) = key.split_once('.') else {
            return Ok(None);
        };
        let value = self.lookup(locale, group, key)?;
        if value.is_some() || locale == self.fallback {
            return Ok(value);
        }
        self.lookup(self.fallback, group, key)
    }

    fn lookup(&self, locale: &str, group: &str, key: &str) -> serde_json::Result<Option<String>> {
        let Some(file) = self.files.get(&format!("{locale}/{group}.json")) else {
            return Ok(None);
        };
        let content: Value = serde_json::from_slice(file)?;
        let value = key.split('.').try_fold(&content, |value, part| value.get(part));
        Ok(value.and_then(Value::as_str).map(str::to_owned))
    }
}
