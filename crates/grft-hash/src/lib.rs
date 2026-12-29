//! Object IDs and the hashes that make them: SHA-1, with collision
//! detection as git uses it, and SHA-256.
//!
//! An [`ObjectId`] always carries its [`ObjectFormat`], so nothing built on
//! it assumes an ID is 20 bytes.

mod format;
mod hasher;
mod oid;
mod short_id;

pub use format::ObjectFormat;
pub use hasher::{
    HashError,
    Hasher,
    hash_object,
};
pub use oid::{
    ObjectId,
    ObjectIdError,
};
pub use short_id::{
    MIN_SHORT_ID_LEN,
    ShortId,
};
