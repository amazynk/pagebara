//! Checks for the recipient of a PDF. File opens scan and parse the same bytes.
use std::path::Path;

use pagebara_app_core::{
    session::{self, OpenError, Opened, Session},
    sharing::{self, ScanResult},
};
use pagebara_i18n::tr;
use pagebara_syntax::Document;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use super::{State, sharing::clamd};
use crate::{AppState, AppWindow, DialogKind, SharingState};

pub(super) enum Checked {
    Opened(Opened, TabSecurity),
    Blocked(String),
}

pub(super) fn open_file(path: &Path, scan: bool) -> Result<Checked, OpenError> {
    let bytes = std::fs::read(path).map_err(OpenError::Io)?;
    check_bytes(path, bytes, scan.then_some(scan_file))
}

fn check_bytes(
    path: &Path,
    bytes: Vec<u8>,
    scanner: Option<impl FnOnce(&[u8]) -> ScanResult>,
) -> Result<Checked, OpenError> {
    let verdict = scanner.map(|check| check(&bytes));
    if let Some(ScanResult::Match(signature)) = verdict {
        return Ok(Checked::Blocked(signature));
    }
    let opened = session::open_bytes(Some(path.to_owned()), bytes)?;
    let mut security = TabSecurity {
        verdict,
        ..Default::default()
    };
    if let Opened::Ready(s) = &opened {
        security.inspect(s);
    }
    Ok(Checked::Opened(opened, security))
}

fn scan_file(bytes: &[u8]) -> ScanResult {
    if bytes.len() > 32 << 20 {
        return ScanResult::Skipped(tr!("This PDF is larger than the 32 MiB scan limit."));
    }
    clamd::Scanner::new().scan(bytes, &|| false)
}

#[derive(Debug, Default)]
struct Audit {
    findings: Vec<sharing::SecurityAlert>,
    incomplete: Option<String>,
    language: &'static str,
}

impl Audit {
    fn read(doc: &Document) -> Self {
        let _budget = pagebara_render::background::enter();
        let language = pagebara_i18n::language().code;
        let report = sharing::inspect(doc);
        Self {
            findings: report.security,
            incomplete: report.incomplete,
            language,
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct TabSecurity {
    audit: Audit,
    generation: Option<u64>,
    busy: bool,
    verdict: Option<ScanResult>,
    scanning: bool,
    verdict_generation: Option<u64>,
    pub(super) dismissed: bool,
}

impl TabSecurity {
    pub(super) fn inspect(&mut self, session: &Session) {
        self.audit = Audit::read(session.doc());
        self.generation = Some(session.generation());
        self.verdict_generation = self.generation;
    }

    fn scan_summary(&self) -> String {
        if self.scanning {
            return tr!("Scanning the PDF for malware…");
        }
        match &self.verdict {
            Some(ScanResult::Match(name)) => tr!("Malware signature found ({})", name),
            Some(ScanResult::NoMatch) => tr!("No malware signatures found."),
            Some(ScanResult::Skipped(why)) => tr!("Malware scan skipped. {}", why),
            None => tr!("Not scanned for malware yet."),
        }
    }

    fn publish(&self, ui: &AppWindow, current: bool) {
        let g = ui.global::<SharingState>();
        let matched = matches!(self.verdict, Some(ScanResult::Match(_)));
        let issue = if !current {
            String::new()
        } else if matched {
            tr!("Malware signature found")
        } else if let Some(first) = self.audit.findings.first() {
            first.title.clone()
        } else if self.audit.incomplete.is_some() {
            tr!("Security check incomplete")
        } else if matches!(self.verdict, Some(ScanResult::Skipped(_))) {
            tr!("Malware scan skipped")
        } else {
            String::new()
        };
        g.set_security_issue(issue.as_str().into());
        g.set_alert_dismissed(self.dismissed);
        g.set_security_match(matched);
        g.set_file_scan(self.scan_summary().into());
        g.set_file_scanning(self.scanning);
        if ui.global::<AppState>().get_dialog() == DialogKind::Incoming {
            let summary = if !current {
                tr!("Checking actions and attachment names…")
            } else if matched || !self.audit.findings.is_empty() {
                issue
            } else if self.audit.incomplete.is_some() {
                tr!("Pagebara could only check part of this PDF.")
            } else {
                tr!("No suspicious actions or attachment names found.")
            };
            let rows: Vec<SharedString> = if current {
                self.audit
                    .findings
                    .iter()
                    .map(|v| v.detail.as_str().into())
                    .collect()
            } else {
                Vec::new()
            };
            g.set_security_summary(summary.into());
            g.set_security_rows(ModelRc::new(VecModel::from(rows)));
            g.set_security_limit(
                if current {
                    self.audit.incomplete.as_deref().unwrap_or_default()
                } else {
                    ""
                }
                .into(),
            );
        }
    }
}

pub(super) fn sync(s: &mut State, ui: &AppWindow) {
    let g = ui.global::<SharingState>();
    g.set_scan_on_open(s.settings.system.scan_pdfs_on_open);
    let Some(t) = s.tab() else {
        g.set_security_issue("".into());
        g.set_alert_dismissed(false);
        g.set_file_scanning(false);
        g.set_file_scan("".into());
        g.set_security_match(false);
        return;
    };
    let generation = t.session.generation();
    if t.security.verdict_generation != Some(generation) {
        t.security.verdict = None;
    }
    let current = t.security.generation == Some(generation)
        && t.security.audit.language == pagebara_i18n::language().code;
    t.security.publish(ui, current);
    if current || t.security.busy {
        return;
    }
    t.security.busy = true;
    let uid = t.uid;
    let doc = t.session.doc().clone();
    pagebara_thread::spawn("pdf-audit", move || {
        let audit = Audit::read(&doc);
        super::post_act(move |_, s, ui| {
            let Some(i) = s.tab_index(uid) else { return };
            let tab = &mut s.tabs[i];
            tab.security.busy = false;
            if tab.session.generation() == generation {
                if tab.security.generation != Some(generation) {
                    tab.security.dismissed = false;
                }
                tab.security.generation = Some(generation);
                tab.security.audit = audit;
            }
            if i == s.active {
                sync(s, ui);
            }
        });
    });
}

pub(super) fn scan_current(s: &mut State, ui: &AppWindow) {
    let Some(tab) = s.tab() else { return };
    if tab.security.scanning {
        return;
    }
    let uid = tab.uid;
    let generation = tab.session.generation();
    let doc = tab.session.doc().clone();
    tab.security.scanning = true;
    sync(s, ui);
    pagebara_thread::spawn("pdf-av", move || {
        let verdict = scan_file(doc.source());
        super::post_act(move |_, s, ui| {
            let Some(i) = s.tab_index(uid) else { return };
            let t = &mut s.tabs[i];
            t.security.scanning = false;
            if t.session.generation() == generation {
                t.security.verdict_generation = Some(generation);
                t.security.verdict = Some(verdict);
                t.security.dismissed = false;
            }
            if s.active == i {
                sync(s, ui);
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_skipped_scan_still_runs_the_document_check_before_display() {
        let bytes = pagebara_samples::report();
        let copy = bytes.clone();
        let outcome = check_bytes(
            Path::new("received.pdf"),
            bytes,
            Some(|data: &[u8]| {
                assert_eq!(data, copy);
                ScanResult::Skipped("offline".into())
            }),
        )
        .unwrap();
        let Checked::Opened(Opened::Ready(session), security) = outcome else {
            panic!("expected a ready tab")
        };
        assert_eq!(security.generation, Some(session.generation()));
        assert!(matches!(security.verdict, Some(ScanResult::Skipped(_))));
    }

    #[test]
    fn whole_file_match_stops_before_the_pdf_parser() {
        let bytes = b"Harmless scanner fixture.".to_vec();
        let result = check_bytes(
            Path::new("received.pdf"),
            bytes,
            Some(|data: &[u8]| {
                assert_eq!(data, b"Harmless scanner fixture.");
                ScanResult::Match("Demo.Marker".into())
            }),
        )
        .unwrap();
        assert!(matches!(result, Checked::Blocked(s) if s == "Demo.Marker"));
    }
}
