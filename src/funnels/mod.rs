//! Ordered, same-host session funnels evaluated over one consistent report snapshot.
mod query;
#[cfg(test)]
mod tests;
mod types;

pub use query::count;
pub use types::{Funnel, ResultRow, Step};
