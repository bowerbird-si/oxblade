//! `BladeEngine` and `FinderLoader` stay usable in constant references, as in 0.3.3.
//!
//! A type with inline interior mutability can't be promoted behind a `const` reference, so
//! these declarations stop compiling if either type gains an inline `Cell`, `RefCell` or
//! `OnceLock`.

use std::mem::MaybeUninit;

use oxblade_laravel::{BladeEngine, FinderLoader};

/// A constant reference to an uninitialised engine.
pub const ENGINE_SLOT: &MaybeUninit<BladeEngine> = &MaybeUninit::uninit();

/// A constant reference to an uninitialised loader.
pub const LOADER_SLOT: &MaybeUninit<FinderLoader<'static>> = &MaybeUninit::uninit();

#[test]
fn engine_and_loader_can_sit_behind_constant_references() {
    assert!(!ENGINE_SLOT.as_ptr().is_null());
    assert!(!LOADER_SLOT.as_ptr().is_null());
}
