//! Business rules. Handlers translate HTTP ↔ DTOs and call these functions;
//! services enforce validation/ownership/locking rules and call repositories.

pub mod auth;
pub mod tasks;
