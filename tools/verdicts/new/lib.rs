//! serfa's adapter and the bounds of its errors, from the server's sources.

#[path = "../../../server/src/bounds.rs"]
mod bounds;
#[path = "../../../server/src/schema.rs"]
mod schema;

pub use schema::JsonSchema;
