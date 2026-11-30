//! Supplemental local checks. Coverage of page and attachment content is independent
//! of the structural verification performed on an exported copy.

mod attachments;
mod pages;

use super::{Inspection, inspect};
use pagebara_i18n::tr;
use pagebara_syntax::Document;
use std::collections::BTreeSet;

pub(super) const MAX_ITEMS: usize = 64;
const MAX_REVIEW_ROWS: usize = 100;

#[derive(Debug)]
pub struct ReviewRow {
    pub label: String,
    /// Zero-based page in the containing PDF. Attached pages are identified by their attachment path.
    pub page: Option<usize>,
    pub attachment: Option<String>,
    pub can_mark: bool,
    pub category: &'static str,
    /// Bounding box in PDF user coordinates, when the finding is located.
    pub bounds: Option<[f64; 4]>,
}

impl ReviewRow {
    pub fn needs_attention(&self) -> bool {
        matches!(
            self.category,
            "redaction"
                | "link_label"
                | "attachment_mismatch"
                | "malware_match"
                | "security_action"
        )
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Cover {
    #[default]
    DarkRectangle,
    SolidRectangle,
    Image,
}

#[derive(Debug, Default)]
pub struct Review {
    pub structure: Inspection,
    pub rows: Vec<ReviewRow>,
    pub total: usize,
    pub attention_total: usize,
    pub limits: BTreeSet<String>,
    /// A concrete example of page content a structural export will preserve.
    pub covered_text_page: Option<usize>,
    first_cover: Cover,
    pub malware_requested: bool,
    pub malware_matches: usize,
    pub malware_no_match: usize,
    pub malware_skipped: usize,
    pub unapplied_mark_page: Option<usize>,
}

impl Review {
    fn covered(&mut self, page: usize, cover: Cover, bounds: [f64; 4]) {
        if self.covered_text_page.is_none() {
            self.covered_text_page = Some(page);
            self.first_cover = cover;
        }
        let label = match cover {
            Cover::DarkRectangle => tr!("Text under a dark rectangle can still be copied."),
            Cover::SolidRectangle => tr!("Text under a solid rectangle can still be copied."),
            Cover::Image => tr!("Text beneath an image can still be copied."),
        };
        self.push(ReviewRow {
            label: tr!("Page {} · {}", page + 1, label),
            page: Some(page),
            category: "redaction",
            bounds: Some(bounds),
            attachment: None,
            can_mark: true,
        });
    }

    /// A page-specific reminder shown before export and on the saved-copy receipt.
    pub fn export_warning(&self) -> String {
        if let Some(page) = self.covered_text_page {
            return match self.first_cover {
                Cover::DarkRectangle => tr!(
                    "Text under the dark rectangle on page {} will still be readable in the saved copy. Redact the text first to remove it.",
                    page + 1
                ),
                Cover::SolidRectangle => tr!(
                    "Text under the solid rectangle on page {} will still be readable in the saved copy. Redact the text first to remove it.",
                    page + 1
                ),
                Cover::Image => tr!(
                    "Text beneath the image on page {} can still be copied from the saved file. Redact the text first to remove it.",
                    page + 1
                ),
            };
        }
        self.unapplied_mark_page.map_or_else(String::new, |page| tr!("The redaction mark on page {} is unapplied. Apply redactions to remove the marked content before saving a copy.", page + 1))
    }

    fn add(&mut self, page: Option<usize>, category: &'static str, label: String) {
        self.located(page, category, label, None);
    }

    fn located(
        &mut self,
        page: Option<usize>,
        category: &'static str,
        label: String,
        bounds: Option<[f64; 4]>,
    ) {
        let row = ReviewRow {
            attachment: None,
            can_mark: false,
            label: match page {
                Some(i) => tr!("Page {} · {}", i + 1, label),
                None => label,
            },
            page,
            category,
            bounds: bounds
                .filter(|b| b.iter().all(|v| v.is_finite()) && b[0] < b[2] && b[1] < b[3]),
        };
        self.push(row);
    }

    fn push(&mut self, row: ReviewRow) {
        self.total += 1;
        self.attention_total += usize::from(row.needs_attention());
        if self.rows.len() < MAX_REVIEW_ROWS {
            self.rows.push(row);
        } else if row.needs_attention()
            && let Some(index) = self
                .rows
                .iter()
                .rposition(|r| !r.needs_attention())
                .or_else(|| {
                    (row.category == "malware_match")
                        .then(|| {
                            self.rows
                                .iter()
                                .rposition(|r| r.category != "malware_match")
                        })
                        .flatten()
                })
        {
            self.rows.remove(index);
            self.rows.push(row);
        }
    }

    /// A local report with stable category names and one-based page numbers.
    pub fn json(&self) -> String {
        use serde_json::json;
        let mut findings: Vec<_> = self
            .rows
            .iter()
            .map(|r| {
                json!({
                    "category": r.category, "page": r.page.map(|p| p+1), "attachment":r.attachment, "description": r.label
                })
            })
            .collect();
        findings.extend(self.structure.findings.iter().zip(&self.structure.finding_objects)
            .map(|(label,&n)| json!({"category":"pdf_structure","object":(n!=0).then_some(n),"description":label})));
        let total = self.total + self.structure.total;
        let data = json!({
            "format":"pagebara-sharing-review-v1",
            "structural_inspection_complete": self.structure.incomplete.is_none(),
            "structural_limit": self.structure.incomplete,
            "content_review_limits": self.limits,
            "local_malware_scan_requested":self.malware_requested,
            "malware_results":{"matched":self.malware_matches,"no_match":self.malware_no_match,"skipped":self.malware_skipped},
            "security_alerts":self.structure.security.iter().map(|a| &a.detail).collect::<Vec<_>>(),
            "scope": ["pdf_structure","page_privacy_indicators","link_labels","rendered_qr_codes","attachment_file_types","nested_pdf_structure","nested_pdf_pages","zip_members"],
            "omitted_findings":total.saturating_sub(findings.len()),
            "findings": findings
        });
        serde_json::to_string_pretty(&data).expect("JSON values can be serialized")
    }

    fn skip(&mut self, reason: String) {
        self.limits.insert(reason);
    }
}

/// Safe presentation of an untrusted display name. Never used as a filesystem path.
pub(super) fn display_name(s: &str) -> String {
    let visible = s.chars().filter(|c| !c.is_control() && !matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'));
    if visible.clone().nth(160).is_none() {
        return visible.collect();
    }
    let mut label: String = visible.clone().take(136).collect();
    label.push('…');
    let suffix: Vec<_> = visible.rev().take(23).collect();
    label.extend(suffix.into_iter().rev());
    label
}

pub fn review(doc: &Document, stop: impl Fn() -> bool) -> Review {
    review_with_scanner(doc, stop, None)
}

#[derive(Debug, PartialEq, Eq)]
pub enum ScanResult {
    Match(String),
    NoMatch,
    Skipped(String),
}

pub type AttachmentScanner<'a> = dyn FnMut(&[u8]) -> ScanResult + 'a;

pub fn review_with_scanner(
    doc: &Document,
    stop: impl Fn() -> bool,
    scanner: Option<&mut AttachmentScanner<'_>>,
) -> Review {
    let _budget = pagebara_render::background::enter();
    let structure = inspect(doc);
    let mut report = Review {
        malware_requested: scanner.is_some(),
        ..Default::default()
    };
    if structure.incomplete.is_none() && !stop() {
        pages::inspect(doc, &mut report, &mut pages::Budget::default(), &stop);
        if !stop() {
            attachments::inspect(doc, &structure, &mut report, &stop, scanner);
        }
    }
    if stop() {
        report.skip(tr!("Content review was cancelled."));
    }
    report.structure = structure;
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn later_warnings_keep_a_place_in_a_full_report() {
        let mut review = Review::default();
        for _ in 0..MAX_REVIEW_ROWS {
            review.add(None, "hidden_layer", "Layer".into());
        }
        review.add(Some(10), "link_label", "Different host".into());
        assert_eq!(review.attention_total, 1);
        assert_eq!(review.total, MAX_REVIEW_ROWS + 1);
        assert_eq!(review.rows.len(), MAX_REVIEW_ROWS);
        assert!(review.rows.iter().any(ReviewRow::needs_attention));
    }
}
