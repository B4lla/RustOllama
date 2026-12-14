//! File adapter for shared SearXNG receipt review.
use crate::browser_local::{failure, read_file, root};
#[cfg(windows)]
pub(crate) use ai_tool_broker::web_policy::browser::reviewed::search::{
    result_receipt, search_url,
};
use ai_tool_broker::web_policy::browser::reviewed::{
    MAX_RECEIPT_BYTES,
    search::{ReviewedSearch, parse},
};
use std::ffi::OsStr;
use std::io;
use std::path::Path;

pub(crate) fn load(
    root_arg: &OsStr,
    receipt: &OsStr,
    expected: &OsStr,
) -> io::Result<ReviewedSearch> {
    let root = root(Path::new(root_arg))?;
    let receipt = receipt
        .to_str()
        .ok_or_else(|| failure("invalid search receipt path"))?;
    let expected = expected
        .to_str()
        .ok_or_else(|| failure("invalid search receipt digest"))?;
    let bytes = read_file(&root, receipt, MAX_RECEIPT_BYTES)?;
    parse(&bytes, expected)
}

pub(crate) fn index(value: &OsStr) -> io::Result<usize> {
    let value = value
        .to_str()
        .ok_or_else(|| failure("invalid result index"))?;
    if value.is_empty()
        || value.len() > 2
        || !value.bytes().all(|b| b.is_ascii_digit())
        || value.len() > 1 && value.starts_with('0')
    {
        return Err(failure("invalid result index"));
    }
    value.parse().map_err(|_| failure("invalid result index"))
}
