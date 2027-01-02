//! Moving a whole shop here from another platform (SHOP-306). A [`reader::Reader`] per platform
//! turns files or API answers into neutral [`record::Record`]s; one writer puts them into the
//! shop, so the check, identity and safety rules exist once.

pub mod decimal;
pub mod reader;
pub mod record;
pub mod woocommerce;
