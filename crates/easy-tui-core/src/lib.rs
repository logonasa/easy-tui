//! Ядро easy-tui: всё, что не зависит от терминала и проверяется тестами.
pub mod archive;
pub mod config;
pub mod dupes;
pub mod entry;
pub mod fsops;
pub mod git;
pub mod journal;
pub mod keymap;
pub mod lang;
pub mod naming;
#[cfg(unix)]
pub mod perms;
pub mod places;
pub mod proc;
pub mod rename;
pub mod selection;
pub mod storage;
pub mod sums;
pub mod sync;
pub mod tasks;
pub mod undo;
pub mod usage;

pub use tokio_util::sync::CancellationToken;
