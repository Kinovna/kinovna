//! Kinovna plugin runtime (modeled like Terraform):
//! a plugin is a standalone program in any language, the server starts it and talks to it
//! via JSON-RPC over stdin/stdout ([`kinovna_plugin_sdk::protocol`]). Packages (a zip per platform)
//! are installed from a file or from a catalog with a SHA-256 check.
//!
//! - [`process`]: start, handshake, restart after a crash;
//! - [`host`]: host API with permissions and namespaces;
//! - [`adapters`]: the process as core extension points (`PluginExtensions`);
//! - [`package`], [`catalog`]: packages and catalogs.

pub mod adapters;
pub mod host;
pub mod process;

// packages and catalogs live in the SDK (shared with the kinovna-plugin tool for publishing plugins)
pub use kinovna_plugin_package::{PluginError, catalog, package};
