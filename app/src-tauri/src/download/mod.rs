//! First-run download of the models and the dictionary.

mod archive;
pub mod assets;
pub mod clock;
pub mod disk;
pub mod error;
mod fetch;
pub mod http;
pub mod job;
pub mod plan;
pub mod progress;
pub mod redirect;
pub mod transport;

#[cfg(test)]
mod tests;
