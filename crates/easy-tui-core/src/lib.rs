//! Ядро easy-tui: всё, что не зависит от терминала и проверяется тестами.
pub mod archive;
pub mod arcfs;
pub mod clash;
pub mod config;
pub mod dsstore;
pub mod dupes;
pub mod eject;
pub mod entry;
pub mod flow;
pub mod folders;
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
pub mod session;
pub mod storage;
pub mod state;
pub mod sums;
pub mod sync;
pub mod tasks;
pub mod trashcan;
pub mod undo;
pub mod usage;

pub use tokio_util::sync::CancellationToken;
