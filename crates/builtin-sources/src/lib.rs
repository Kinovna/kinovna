//! Built-in source types: `local` (a file in a storage root) and `http` (a direct link).

pub mod http;
pub mod local;

pub use http::HttpSource;
pub use local::LocalSource;
