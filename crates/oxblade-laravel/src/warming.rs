use std::{path::Path, sync::OnceLock};

use laravel::{
    context::Context,
    view::{Template, view},
};
use laravel_core::embed::Embedded;

use crate::{fail, nested::RegisteredBlade};

const DIRECTORY: &str = "\0oxblade-embedded-warmup";
const STEM: &str = "empty\0";
const FILE: &str = "empty\0.blade.html";

pub(crate) const SOURCE: Embedded = Embedded::__new(
    DIRECTORY,
    &[(FILE, include_bytes!("warmup/empty.blade.html"))],
);

struct WarmupView {
    namespace: String,
    name: String,
}

fn warmup_view() -> Option<&'static WarmupView> {
    static VIEW: OnceLock<Option<WarmupView>> = OnceLock::new();
    VIEW.get_or_init(|| {
        let nonce = laravel_core::str::try_random(32).ok()?;
        let namespace = format!("oxblade-warm-{nonce}\0");
        let name = format!("{namespace}::{STEM}");
        Some(WarmupView { namespace, name })
    })
    .as_ref()
}

pub(crate) fn namespace() -> Option<&'static str> {
    // Laravel 0.2 accepts NUL in logical names but the OS rejects it in both
    // override paths and source-directory paths, including in debug mode.
    Some(warmup_view()?.namespace.as_str())
}

pub(crate) fn is_warmup(template: &Template<'_>) -> laravel::Result<bool> {
    if !warmup_view().is_some_and(|warmup| warmup.name == template.name()) {
        return Ok(false);
    }
    if template.path() != Path::new(DIRECTORY).join(FILE) {
        return Err(fail("the internal Blade warm-up view was replaced"));
    }
    Ok(true)
}

/// Attaches the current application's Laravel finder before the first Blade render.
///
/// Call this in [`laravel::foundation::ApplicationBuilder::booted`], after
/// service providers have booted and Laravel has installed its views. Once the
/// finder is available, this is a no-op. The internal empty view bypasses Blade
/// compilation, application helpers and rendering extensions.
///
/// # Errors
///
/// Fails outside a booted Laravel context or if `BladeServiceProvider` has not
/// directly registered a `BladeEngine` with the application.
pub fn warm() -> laravel::Result<()> {
    if Context::current().is_none() {
        return Err(fail(
            "Blade warm-up requires a Laravel application context after providers boot",
        ));
    }
    let registration = RegisteredBlade::current(&laravel::config()).ok_or_else(|| {
        fail("Blade warm-up requires a directly registered Blade engine after providers boot")
    })?;
    if registration.finder().is_some() {
        return Ok(());
    }
    let warmup = warmup_view()
        .ok_or_else(|| fail("could not initialize the internal Blade warm-up view"))?;
    // The logical name has no extension. Laravel can only find the one embedded
    // file, whose full extension is `blade.html`, through the witnessed slot.
    let _ = view(warmup.name.as_str(), ()).render()?;
    if registration.finder().is_none() {
        return Err(fail(
            "the internal Blade warm-up view did not capture the finder",
        ));
    }
    Ok(())
}
