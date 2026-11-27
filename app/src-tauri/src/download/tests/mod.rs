//! Tests for the download core. The job runs against an in-memory transport
//! with small made-up assets, so no test touches the network, except
//! `real_network`, which is `#[ignore]`d and run only by hand.

mod archive;
mod assets;
mod dest;
mod fake;
mod http;
mod job;
mod plan;
mod real_network;
mod redirect;
mod report;
mod support;
