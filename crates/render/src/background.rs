//! Limits shared by file-manager previews and folder indexing.

use std::{
    fs::File,
    io::{self, Read},
    path::Path,
};

use pagebara_content::{Interpreter, extract_text};
use pagebara_pages::PageTree;
use pagebara_syntax::{Dict, Document};

pub fn interpreter(doc: &Document) -> Interpreter<'_> {
    Interpreter::new(doc).with_content_limits(16 << 20, 500_000)
}

/// The drawing resources of a page, including inherited entries.
pub fn page_resources(doc: &Document, page: &Dict) -> Dict {
    super::inherited(doc, page, b"Resources")
        .and_then(|o| doc.resolve(&o).as_dict().cloned())
        .unwrap_or_default()
}

/// Extracts consecutive pages up to the background index limits. The flag tells callers
/// whether text was omitted. Cancellation is checked between pages.
pub fn index_text(
    doc: &Document,
    max_text: usize,
    per_page: usize,
    stop: impl Fn() -> bool,
) -> (Vec<String>, bool) {
    let _share = enter();
    let tree = PageTree::open(doc);
    let mut interp = interpreter(doc);
    let mut out = Vec::new();
    let mut remaining = max_text.min(MAX_INDEX_TEXT);
    let mut truncated = false;
    for i in 0..tree.len().min(MAX_INDEX_PAGES) {
        if remaining == 0 || stop() {
            break;
        }
        let Some(obj) = tree.page(i).and_then(|p| doc.get(p.r)) else {
            break;
        };
        let Some(dict) = obj.as_dict() else { break };
        let resources = page_resources(doc, dict);
        let Some(list) = interp.try_page(dict, &resources) else {
            break;
        };
        let mut text = extract_text(doc, &list).text;
        let limit = remaining.min(per_page);
        if text.len() > limit {
            truncated = true;
            text.truncate(text.floor_char_boundary(limit));
        }
        remaining -= text.len();
        out.push(text);
    }
    let partial = truncated || out.len() < tree.len();
    (out, partial)
}

pub const MAX_FILE: u64 = 128 << 20;
const MAX_INDEX_PAGES: usize = 4096;
pub const MAX_INDEX_TEXT: usize = 8 << 20;

/// Charges decoder reservations to the background workers' shared allowance.
pub fn enter() -> pagebara_budget::ShareGuard {
    pagebara_budget::enter_share(pagebara_budget::Share::Thumbnails)
}

pub fn read_file(path: &Path) -> io::Result<Vec<u8>> {
    if !std::fs::metadata(path)?.is_file() {
        return Err(io::Error::other(
            "background processing requires a regular file",
        ));
    }
    let f = File::open(path)?;
    let meta = f.metadata()?;
    if meta.len() > MAX_FILE {
        return Err(io::Error::new(
            io::ErrorKind::FileTooLarge,
            "file exceeds the background processing limit",
        ));
    }
    let mut bytes = Vec::new();
    f.take(MAX_FILE + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_FILE {
        return Err(io::Error::new(
            io::ErrorKind::FileTooLarge,
            "file exceeds the background processing limit",
        ));
    }
    Ok(bytes)
}
