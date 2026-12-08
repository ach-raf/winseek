//! `winseek-dict` — the schema-v3 dictionary engine.
//!
//! Pure Rust by contract: no Tauri, no HTTP client, no async runtime. The app's `dict.rs`
//! is a thin command layer over [`Engine`]; a headless test can build a fixture pack and
//! assert a lookup, which is what S1 exists for.
//!
//! One rule on both sides of a comparison: [`key`] is `winseek_dictnorm::key`, used by the
//! pack writer and by the reader. Normalisation is never re-implemented in TypeScript.
//!
//! The format is `docs/specs/2026-12-07-dictionary-spotlight-prd.md` §4.3.

pub mod engine;
pub mod schema;
pub mod stardict;

mod pack;

pub use engine::{
    pos_rank, Catalog, DictEntry, DictResult, Engine, Related, Sense, SourceCfg, SourceHit,
    SourceRow, Suggestion, Translation,
};
pub use schema::{PackInfo, META_KEYS, SCHEMA_SQL, SCHEMA_VERSION};
pub use winseek_dictnorm::key;
