//! Application dictionaries and request-local translations for Blade.

use std::{path::PathBuf, sync::Mutex};

use laravel::{
    config::{Config, Env},
    context::{self, Context},
};
use oxblade::{
    engine::EnvironmentBuilder,
    error::{Error, ErrorKind, Result},
    loader::Loader,
    translate::{JsonTranslator, Number, TranslationLine, Translator},
};

const LOCALE: &str = "oxblade.locale";

/// Blade's locale settings, stored in the application's configuration with `Config::set`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TranslationConfig {
    /// Locale used in the absence of a request or helper locale.
    pub locale: String,
    /// Fallback used for group lines and pluralization. An empty string disables fallback.
    pub fallback_locale: String,
}

impl TranslationConfig {
    /// Reads `APP_LOCALE` and `APP_FALLBACK_LOCALE` from the framework's application environment.
    pub fn from_env(env: &Env) -> Self {
        let defaults = Self::default();
        Self {
            locale: env.get("APP_LOCALE").unwrap_or(defaults.locale),
            fallback_locale: env
                .get("APP_FALLBACK_LOCALE")
                .unwrap_or(defaults.fallback_locale),
        }
    }
}

impl Default for TranslationConfig {
    fn default() -> Self {
        Self {
            locale: "en".into(),
            fallback_locale: "en".into(),
        }
    }
}

/// Sets the locale for Blade renders in the current request context.
pub fn set_locale(locale: &str) -> laravel::Result<()> {
    if Context::current().is_none() {
        return Err(crate::fail(
            "setting the Blade locale requires an application context",
        ));
    }
    if locale.contains(['/', '\\', '\0']) || locale.contains("..") {
        return Err(crate::fail("Invalid characters present in locale."));
    }
    context::add_hidden(LOCALE, locale);
    Ok(())
}

pub(crate) fn request_locale() -> Option<String> {
    Context::current().and_then(|_| context::get_hidden(LOCALE))
}

#[derive(Default)]
pub(crate) struct TranslationRuntime(Mutex<Option<CachedTranslations>>);

struct CachedTranslations {
    directory: PathBuf,
    settings: TranslationConfig,
    translator: ApplicationTranslator,
}

impl TranslationRuntime {
    pub(crate) fn configure<L: Loader>(
        &self,
        builder: EnvironmentBuilder<L>,
        config: &Config,
    ) -> Result<EnvironmentBuilder<L>> {
        let directory = config.app.base_path.join("lang");
        let settings = config
            .get::<TranslationConfig>()
            .cloned()
            .unwrap_or_default();
        let mut cached = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(cached) = cached.as_ref()
            && cached.directory == directory
            && cached.settings == settings
        {
            return Ok(builder.translator(cached.translator.clone()));
        }
        let translator = ApplicationTranslator(
            JsonTranslator::load(&directory, &settings.locale)?
                .with_fallback(&settings.fallback_locale),
        );
        *cached = Some(CachedTranslations {
            directory,
            settings,
            translator: translator.clone(),
        });
        Ok(builder.translator(translator))
    }
}

#[derive(Clone)]
struct ApplicationTranslator(JsonTranslator);

/// Adds the stock Laravel pagination labels as fallbacks to a JSON dictionary.
pub fn with_pagination_defaults(dictionary: JsonTranslator) -> impl Translator + Clone {
    ApplicationTranslator(dictionary)
}

impl ApplicationTranslator {
    fn pagination_default(&self, key: &str, locale: Option<&str>) -> Option<&'static str> {
        let default = match key {
            "pagination.previous" => "&laquo; Previous",
            "pagination.next" => "Next &raquo;",
            _ => return None,
        };
        (!self.0.contains_line(key, locale)).then_some(default)
    }
}

impl Translator for ApplicationTranslator {
    fn get(&self, key: &str, replace: &[(&str, &str)], locale: Option<&str>) -> String {
        self.pagination_default(key, locale)
            .map_or_else(|| self.0.get(key, replace, locale), str::to_owned)
    }

    fn choice(
        &self,
        key: &str,
        number: Number,
        replace: &[(&str, &str)],
        locale: Option<&str>,
    ) -> String {
        self.0.choice(key, number, replace, locale)
    }

    fn has(&self, key: &str, locale: Option<&str>) -> bool {
        self.pagination_default(key, locale).is_some() || self.0.has(key, locale)
    }

    fn get_for_template(
        &self,
        key: &str,
        replace: &[(&str, &str)],
        locale: Option<&str>,
        max_bytes: usize,
    ) -> Result<TranslationLine> {
        if let Some(default) = self.pagination_default(key, locale) {
            if default.len() > max_bytes {
                return Err(Error::new(
                    ErrorKind::Limit,
                    "render output limit exceeded while evaluating a translation",
                    None,
                ));
            }
            if replace.is_empty() {
                return Ok(TranslationLine::Trusted(default));
            }
            return Ok(TranslationLine::Text(default.to_owned()));
        }
        self.0.get_for_template(key, replace, locale, max_bytes)
    }

    fn get_metered(
        &self,
        key: &str,
        replace: &[(&str, &str)],
        locale: Option<&str>,
        max_bytes: usize,
        work: Option<&oxblade::engine::RenderBudget>,
    ) -> Result<TranslationLine> {
        if self.pagination_default(key, locale).is_some() {
            return self.get_for_template(key, replace, locale, max_bytes);
        }
        self.0.get_metered(key, replace, locale, max_bytes, work)
    }

    fn choice_metered(
        &self,
        key: &str,
        number: Number,
        replace: &[(&str, &str)],
        locale: Option<&str>,
        max_bytes: usize,
        work: Option<&oxblade::engine::RenderBudget>,
    ) -> Result<String> {
        self.0
            .choice_metered(key, number, replace, locale, max_bytes, work)
    }

    fn choice_for_template(
        &self,
        key: &str,
        number: Number,
        replace: &[(&str, &str)],
        locale: Option<&str>,
        max_bytes: usize,
    ) -> Result<String> {
        self.0
            .choice_for_template(key, number, replace, locale, max_bytes)
    }
}
