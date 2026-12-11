//! Mods: the rules shared by the modder commands, the catalog and the index
//! CI. The runtime design is the game document's (docs/modding.md).

pub mod check;
pub mod index;
pub mod index_ci;
pub mod install;
pub mod last_run;
pub mod library;
pub mod manifest;
pub mod new;
pub mod pack;
pub mod reach;
pub mod readme;
pub mod release_zip;
pub mod repository;
pub mod resolve;
pub mod run;
pub mod sources;
pub mod submit;
#[cfg(test)]
pub(crate) mod test_server;
pub mod version;
