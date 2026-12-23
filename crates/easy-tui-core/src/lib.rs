//! Ядро easy-tui: всё, что не зависит от терминала и проверяется тестами.
pub mod archive;
pub mod config;
pub mod entry;
pub mod fsops;
pub mod keymap;
pub mod lang;
pub mod naming;
pub mod places;
pub mod proc;
pub mod rename;
pub mod selection;
pub mod storage;
pub mod tasks;

pub use tokio_util::sync::CancellationToken;
