//! Read one exposed page from an application-owned database.
use crate::method::{Contract, Limits};
use serde::{Deserialize, Serialize};

#[cfg(feature = "db-store")]
mod mount;

/// Read-only Explorer query, shared by the mount and signed clients.
pub struct Browse;
impl Contract for Browse {
    const NAME: &'static str = "canic_db_browse";
    const ID: u64 = ic_wire::method_id("canic.db.browse.v1");
    const REQUEST: Limits = Limits {
        bytes: 2048,
        allocation: 64 * 1024,
        nodes: 4096,
        depth: 16,
    };
    const REPLY: Limits = Limits {
        bytes: 64 * 1024,
        allocation: 2 * 1024 * 1024,
        nodes: 65536,
        depth: 64,
    };
    type Input = Request;
    type Output = Result<Page, Refusal>;
}

/// Caller-visible reasons a page could not be served.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "inspection", derive(ic_wire::WireSchema))]
pub enum Refusal {
    /// Unknown or unexposed store or entity.
    UnknownEntity,
    /// The requested page exceeds the admitted limits.
    Limit,
    /// The continuation cannot resume the selected traversal.
    InvalidCursor,
    /// Invalid key or conflicting page positions.
    InvalidPosition,
    /// The exposed database is unavailable.
    Unavailable,
}

/// Maximum rows and projected value bytes per page. Applications can lower either bound.
#[derive(Clone, Copy)]
pub struct PageLimits {
    /// Maximum rows, at most 32.
    pub rows: u8,
    /// Maximum projected database bytes, at most 4096.
    pub bytes: u16,
}
/// Default page limits.
pub const PAGE_LIMITS: PageLimits = PageLimits {
    rows: 32,
    bytes: 4096,
};

/// One bounded lookup or live page.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "inspection", derive(ic_wire::WireSchema))]
pub struct Request {
    /// Application-exposed stable store key.
    pub store: String,
    /// Qualified entity name.
    pub entity: String,
    /// Continuation for a live page.
    pub after: Option<super::CursorBytes>,
    /// Exact primary key components, in declared order.
    pub key: Option<Vec<String>>,
    /// Maximum returned rows.
    pub rows: u8,
    /// Encoded database value budget.
    pub bytes: u16,
}
/// Visible projection for the browser.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "inspection", derive(ic_wire::WireSchema))]
pub struct Page {
    /// Hex schema fingerprint.
    pub fingerprint: String,
    /// Visible column names in row order.
    pub columns: Vec<String>,
    /// Rows in primary order.
    pub rows: Vec<Vec<Cell>>,
    /// Continuation for the same projection.
    pub next: Option<super::CursorBytes>,
}
/// Schema supplies scalar types. Separate tags preserve absent, truncated and literal text.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "inspection", derive(ic_wire::WireSchema))]
pub enum Cell {
    /// Missing optional value.
    Absent,
    /// Value omitted to fit the budget.
    Truncated,
    /// Lossless text for the declared scalar.
    Scalar(String),
    /// List or ordered set elements.
    Sequence(Vec<Self>),
    /// Ordered key/value pairs.
    Map(Vec<(Self, Self)>),
    /// Named record fields.
    Record(Vec<(String, Self)>),
    /// Selected enum case and optional payload.
    Variant(String, Option<Box<Self>>),
}

#[cfg(feature = "db-store")]
#[doc(hidden)]
#[must_use]
pub fn hex(bytes: &[u8], prefix: &str) -> String {
    use std::fmt::Write;
    let mut text = String::with_capacity(prefix.len() + bytes.len() * 2);
    text.push_str(prefix);
    for byte in bytes {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

/// Encode the mounted query's owned reply.
/// # Errors
/// A page exceeding its budget returns a typed limit refusal. Propagates other Wire errors.
#[cfg(feature = "db-store")]
#[doc(hidden)]
#[allow(clippy::needless_pass_by_value)]
pub fn encode(reply: Result<Page, Refusal>) -> Result<Vec<u8>, ic_wire::Error> {
    match Browse::encode_reply(&reply) {
        Err(ic_wire::Error::Limit(_)) => Browse::encode_reply(&Err(Refusal::Limit)),
        result => result,
    }
}
