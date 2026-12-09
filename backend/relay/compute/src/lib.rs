//! The Relay Server's compute side: the work each `relay-child` process does,
//! and the messages it exchanges with the Relay webserver.
//!
//! One process per task, as in EDMS: the webserver writes an [`IpcRequest`]
//! to the child's stdin, and the child POSTs an [`IpcCallback`] back.

pub mod ipc;
pub mod share;
pub mod tasks;
