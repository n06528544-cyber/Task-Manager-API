//! Data access. All SQL in the crate lives in this module tree; handlers and
//! services never build queries. Every query is parameterized — the only
//! dynamically assembled SQL is the task list, where column/order fragments
//! come from a fixed whitelist match and every value is bound.

pub mod rate_limits;
pub mod refresh_tokens;
pub mod tasks;
pub mod users;
