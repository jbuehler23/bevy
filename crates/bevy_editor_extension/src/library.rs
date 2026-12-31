#![expect(
    unsafe_code,
    reason = "The compiler cannot check what is in a library that is opened at runtime."
)]

use core::mem::ManuallyDrop;

use alloc::string::ToString;
use bevy_app::App;

use crate::{metadata::CheckedLibrary, ExtensionError};

/// The function that `bevy::editor_extension!` exports.
pub(crate) type Entry = fn(&mut App);

/// Opens `library` for as long as the program runs and returns the function that adds its plugin.
pub(crate) fn open(library: &CheckedLibrary) -> Result<Entry, ExtensionError> {
    let refused = |error: libloading::Error| ExtensionError::Open(error.to_string());

    // All symbols are looked up at once, so a library that misses one is refused before its code runs.
    // SAFETY: A `CheckedLibrary` is only made for the file its metadata describes, when that was built
    // from the same Bevy with the same compiler and settings as the shared library in this process. Its
    // initializers are those of a Rust library, which have no requirements of their own. Code an author
    // adds to it is trusted like that of any other dependency, as the crate's documentation says.
    #[cfg(unix)]
    let opened: Result<libloading::Library, _> = unsafe {
        use libloading::os::unix::{Library, RTLD_LOCAL, RTLD_NOW};
        Library::open(Some(library.path()), RTLD_NOW | RTLD_LOCAL).map(Into::into)
    };
    // SAFETY: The same as above.
    #[cfg(not(unix))]
    let opened = unsafe { libloading::Library::new(library.path()) };
    let opened = ManuallyDrop::new(opened.map_err(refused)?);

    // SAFETY: `editor_extension!` exports the function under this name with the type `Entry`. The library
    // was compiled against the same `App` by the same compiler, so both agree on how it is called.
    let entry = unsafe { opened.get::<Entry>(b"bevy_editor_extension\0") };
    // The pointer stays valid without the borrow, since the library is never closed.
    entry.map(|entry| *entry).map_err(refused)
}
