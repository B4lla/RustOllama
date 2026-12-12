//! File adapter for the shared offline receipt validator.
use crate::browser_local::{failure, read_file, root, run_panel_with_origin};
pub(crate) use ai_tool_broker::web_policy::browser::reviewed::receipt::Origin;
use ai_tool_broker::web_policy::browser::reviewed::{MAX_RECEIPT_BYTES, receipt::parse};
use std::ffi::OsStr;
use std::io::{self, BufRead, Write};
use std::path::Path;

pub(crate) fn session(
    root_arg: &OsStr,
    receipt: &OsStr,
    expected: &OsStr,
    input: impl BufRead,
    output: impl Write,
) -> io::Result<()> {
    let root = root(Path::new(root_arg))?;
    let receipt = receipt
        .to_str()
        .ok_or_else(|| failure("invalid receipt name"))?;
    let reviewed = expected
        .to_str()
        .ok_or_else(|| failure("invalid receipt hash"))?;
    let load = || {
        let bytes = read_file(&root, receipt, MAX_RECEIPT_BYTES)?;
        parse(&bytes, reviewed)
    };
    let (_, origin) = load()?;
    run_panel_with_origin(
        || load().map(|(panel, _)| panel),
        Some(&origin),
        input,
        output,
    )
}
