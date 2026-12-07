use std::{
    cell::{Cell, RefCell},
    collections::hash_map::RandomState,
    hash::{BuildHasher as _, Hasher as _},
    path::Path,
    rc::Rc,
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};

use laravel::{
    context::Context,
    embed::Embedded,
    view::{Template, view},
};

use crate::{
    fail,
    nested::{LiveViewIdentity, RegisteredBlade},
};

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

fn warmup_nonce() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let mut hasher = blake3::Hasher::new();
    for _ in 0..2 {
        let state = RandomState::new();
        hasher.update(&state.build_hasher().finish().to_le_bytes());
    }
    hasher.update(&std::process::id().to_le_bytes());
    hasher.update(&COUNTER.fetch_add(1, Ordering::Relaxed).to_le_bytes());
    hasher.finalize().to_hex().as_str()[..32].to_owned()
}

fn warmup_view() -> &'static WarmupView {
    static VIEW: OnceLock<WarmupView> = OnceLock::new();
    VIEW.get_or_init(|| {
        let nonce = warmup_nonce();
        let namespace = format!("oxblade-warm-{nonce}\0");
        let name = format!("{namespace}::{STEM}");
        WarmupView { namespace, name }
    })
}

pub(crate) fn namespace() -> &'static str {
    // Laravel 0.2 accepts NUL in logical names but the OS rejects it in both
    // override paths and source-directory paths, including in debug mode.
    warmup_view().namespace.as_str()
}

const REPLACED: &str = "Blade warm-up view was replaced";
const NOT_RENDERED: &str = "Blade warm-up view was not rendered by the oxblade engine";

struct Attempt {
    target: LiveViewIdentity,
    registration: *const RegisteredBlade,
    captured: Rc<Cell<bool>>,
}

thread_local! {
    static ATTEMPT: RefCell<Option<Attempt>> = const { RefCell::new(None) };
}

struct RestoreAttempt(Option<Attempt>);

impl Drop for RestoreAttempt {
    fn drop(&mut self) {
        ATTEMPT.with(|slot| slot.replace(self.0.take()));
    }
}

pub(crate) fn claim(
    registration: &RegisteredBlade,
    template: &Template<'_>,
) -> laravel::Result<Option<Rc<Cell<bool>>>> {
    if warmup_view().name != template.name() {
        return Ok(None);
    }
    if template.path() != Path::new(DIRECTORY).join(FILE) {
        return Err(fail(REPLACED));
    }
    let captured = ATTEMPT.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.as_ref().is_some_and(|attempt| {
            std::ptr::eq(attempt.registration, registration)
                && attempt.target.matches(template.name())
        }) {
            Ok(slot.take().map(|attempt| attempt.captured))
        } else {
            Err(fail(NOT_RENDERED))
        }
    })?;
    // The path is not a content identity for a synthetic embedded view.
    // Check the raw empty source without running application preparation hooks.
    let source = template.source().map_err(|error| error.context(REPLACED))?;
    if !source.is_empty() {
        return Err(fail(REPLACED));
    }
    Ok(captured)
}

/// Attaches the current application's Laravel finder before the first Blade render.
///
/// Call this in [`laravel::foundation::ApplicationBuilder::booted`], after
/// service providers have booted and Laravel has installed its views. Once the
/// finder is available, this is a no-op. The internal empty view bypasses Blade
/// compilation, application helpers and rendering extensions. It runs in a fresh
/// context for the same application without inheriting request shares or sessions.
///
/// The internal namespace is not secret. Re-registering it is unsupported and
/// detected if it causes dispatch to miss the registered Blade engine or view.
///
/// # Errors
///
/// Fails outside a booted Laravel context, if `BladeServiceProvider` has not
/// directly registered a `BladeEngine`, or if the registered engine did not
/// capture the finder during this call. Log the error rather than failing boot
/// if the application can continue without early re-minting.
pub fn warm() -> laravel::Result<()> {
    let context = Context::current().ok_or_else(|| {
        fail("Blade warm-up requires a Laravel application context after providers boot")
    })?;
    let registration = RegisteredBlade::current(&laravel::config()).ok_or_else(|| {
        fail("Blade warm-up requires a directly registered Blade engine after providers boot")
    })?;
    if registration.finder().is_some() {
        return Ok(());
    }
    let warmup = warmup_view();
    let view = view(warmup.name.as_str(), ());
    let captured = Rc::new(Cell::new(false));
    let attempt = Attempt {
        target: LiveViewIdentity::of(&view),
        registration: std::ptr::from_ref(registration.as_ref()),
        captured: Rc::clone(&captured),
    };
    let _restore = RestoreAttempt(ATTEMPT.with(|slot| slot.replace(Some(attempt))));
    // Laravel cannot target an exact engine: even explicit suffixes use its
    // extension priority. The per-call acknowledgement proves who rendered it.
    let result = crate::core_compat::in_fresh_application_context(&context, || view.render());
    if !captured.get() {
        return Err(match result {
            Ok(_) => fail(NOT_RENDERED),
            Err(error) => error.context(NOT_RENDERED),
        });
    }
    result.map(|_| ())
}
