// Modules marked `#[cfg(feature = "host")]` need the filesystem, the OS clock,
// or a CSPRNG. Everything else is portable and compiles for
// wasm32-unknown-unknown, which is what `crates/futo-notes-wasm` builds so the
// TypeScript editor can call these rules instead of re-implementing them.
#[cfg(feature = "host")]
pub mod conflict_names;
#[cfg(feature = "host")]
pub mod e2ee;
pub mod files;
#[cfg(feature = "host")]
pub mod hash;
pub mod image;
#[cfg(feature = "host")]
pub mod merge;
