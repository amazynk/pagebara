//! Checks for the recipient of a PDF. File opens scan and parse the same bytes.
use std::{path::Path, rc::Rc};

use pagebara_app_core::{
    session::{self, OpenError, Opened, Session},
    sharing::{self, AlertKind, ScanResult},
};
use pagebara_i18n::{tr, trn};
use pagebara_syntax::Document;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use super::{App, State, sharing::clamd};
use crate::{AppState, AppWindow, DialogKind, SecurityCheck, SharingState};

// The levels of a verdict and of a line of the report, as `SecurityCheck` has them in Slint.
const CHECKING: i32 = -1;
const FINE: i32 = 0;
const LOOK: i32 = 1;
const DANGER: i32 = 2;
const UNCHECKED: i32 = 3;

/// How many times the note under the shield says that a PDF was checked.
const CHECKED_NOTES: u8 = 3;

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
    web_links: usize,
    attachments: (usize, bool),
    language: &'static str,
}

impl Audit {
    fn read(doc: &Document) -> Self {
        let _budget = pagebara_render::background::enter();
        let language = pagebara_i18n::language().code;
        let report = sharing::inspect(doc);
        Self {
            web_links: report.web_links(),
            attachments: report.attachments(),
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

    /// The verdict: its level, its title and what it means for the reader.
    fn verdict(&self, current: bool) -> (i32, String, String) {
        if !current {
            return (CHECKING, tr!("Checking this PDF…"), String::new());
        }
        if matches!(self.verdict, Some(ScanResult::Match(_))) {
            return (
                DANGER,
                tr!("Malware signature found"),
                tr!(
                    "ClamAV on this device matched a malware signature in this PDF. Close it unless you are sure where it came from."
                ),
            );
        }
        if let Some(first) = self.audit.findings.first() {
            let explain = match first.kind {
                AlertKind::Script if first.on_open => {
                    tr!(
                        "This PDF tried to run JavaScript when it opened. Pagebara doesn’t run scripts, so nothing ran."
                    )
                }
                AlertKind::Script => tr!(
                    "This PDF contains JavaScript. Pagebara doesn’t run scripts, so it can’t run here."
                ),
                AlertKind::Action if first.on_open => tr!(
                    "This PDF tried to open a website when it opened. Pagebara opens a link only when you click it, and asks first."
                ),
                AlertKind::Action => tr!(
                    "This PDF has actions that open other files, send form data or play media. Pagebara doesn’t open other files or play media, and asks before anything goes to a website."
                ),
                AlertKind::Link => tr!(
                    "A link in this PDF points to a file on this device or an address Pagebara can’t check. Pagebara won’t open it."
                ),
                AlertKind::Attachment => tr!(
                    "An attachment is named like a program or a script. Pagebara never opens attachments on its own; don’t run it unless you trust the sender."
                ),
            };
            return (LOOK, first.title.clone(), explain);
        }
        if let Some(why) = &self.audit.incomplete {
            return (LOOK, tr!("Security check incomplete"), why.clone());
        }
        if let Some(ScanResult::Skipped(why)) = &self.verdict {
            return (LOOK, tr!("Malware scan skipped"), why.clone());
        }
        (
            FINE,
            tr!("Nothing suspicious"),
            tr!(
                "No scripts, automatic actions or attachments named like programs. Pagebara asks before it opens a link."
            ),
        )
    }

    /// The lines of the report for the document's own checks, in a fixed order.
    fn checks(&self) -> Vec<SecurityCheck> {
        let found = |kind: AlertKind| -> Vec<SharedString> {
            self.audit
                .findings
                .iter()
                .filter(|a| a.kind == kind)
                .map(|a| a.detail.as_str().into())
                .collect()
        };
        let line =
            |name: String, level: i32, status: String, details: Vec<SharedString>| SecurityCheck {
                name: name.into(),
                level,
                status: status.into(),
                details: ModelRc::new(VecModel::from(details)),
            };
        let scripts = found(AlertKind::Script);
        let actions = found(AlertKind::Action);
        let links = found(AlertKind::Link);
        let attachments = found(AlertKind::Attachment);
        let none = tr!("None found");
        let (files, more) = self.audit.attachments;
        vec![
            if scripts.is_empty() {
                line(tr!("Scripts"), FINE, none.clone(), scripts)
            } else {
                let n = scripts.len() as u64;
                // TRANSLATORS: scripts in the PDF; Pagebara has no JavaScript engine
                let status = trn!("{n} found · never run", "{n} found · never run", n);
                line(tr!("Scripts"), LOOK, status, scripts)
            },
            if actions.is_empty() {
                line(tr!("Actions"), FINE, none.clone(), actions)
            } else {
                let n = actions.len() as u64;
                let status = trn!("{n} found", "{n} found", n);
                line(tr!("Actions"), LOOK, status, actions)
            },
            if !links.is_empty() {
                let n = links.len() as u64;
                let status = trn!("{n} blocked", "{n} blocked", n);
                line(tr!("Links"), LOOK, status, links)
            } else if self.audit.web_links > 0 {
                let n = self.audit.web_links as u64;
                let status = trn!(
                    "{n} web address · asks before opening",
                    "{n} web addresses · asks before opening",
                    n
                );
                line(tr!("Links"), FINE, status, links)
            } else {
                line(tr!("Links"), FINE, tr!("No web links"), links)
            },
            if !attachments.is_empty() {
                let n = attachments.len() as u64;
                let status = trn!("{n} named like a program", "{n} named like programs", n);
                line(tr!("Attachments"), LOOK, status, attachments)
            } else if files > 0 {
                let n = files as u64;
                let status = if more {
                    trn!("More than {n} file", "More than {n} files", n)
                } else {
                    trn!("{n} file", "{n} files", n)
                };
                line(tr!("Attachments"), FINE, status, attachments)
            } else {
                line(tr!("Attachments"), FINE, tr!("None"), attachments)
            },
        ]
    }

    /// The malware scan's line of the report.
    fn scan_line(&self, clamav: i32) -> (i32, String) {
        if self.scanning {
            return (CHECKING, tr!("Scanning…"));
        }
        match &self.verdict {
            Some(ScanResult::Match(name)) => (DANGER, tr!("Signature found: {}", name)),
            Some(ScanResult::NoMatch) => (FINE, tr!("No malware signatures found")),
            Some(ScanResult::Skipped(why)) => (UNCHECKED, tr!("Skipped. {}", why)),
            None if clamav == 2 => (
                UNCHECKED,
                tr!("Optional. ClamAV isn’t running on this device."),
            ),
            None => (UNCHECKED, tr!("Not scanned yet")),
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
        let (level, summary, explain) = self.verdict(current);
        g.set_security_issue(issue.as_str().into());
        g.set_alert_dismissed(self.dismissed);
        g.set_security_match(matched);
        g.set_security_level(level);
        g.set_security_explain(explain.into());
        g.set_file_scan(self.scan_summary().into());
        g.set_file_scanning(self.scanning);
        if ui.global::<AppState>().get_dialog() == DialogKind::Incoming {
            let rows: Vec<SharedString> = if current {
                self.audit
                    .findings
                    .iter()
                    .map(|v| v.detail.as_str().into())
                    .collect()
            } else {
                Vec::new()
            };
            let checks = if current { self.checks() } else { Vec::new() };
            let (scan_level, scan_status) = self.scan_line(g.get_clamav());
            g.set_security_summary(summary.into());
            g.set_security_rows(ModelRc::new(VecModel::from(rows)));
            g.set_security_checks(ModelRc::new(VecModel::from(checks)));
            g.set_scan_level(scan_level);
            g.set_scan_status(scan_status.into());
            // An incomplete check is the verdict itself unless something else is.
            let limit = if current && (matched || !self.audit.findings.is_empty()) {
                self.audit.incomplete.as_deref().unwrap_or_default()
            } else {
                ""
            };
            g.set_security_limit(limit.into());
        }
    }
}

/// Asks whether ClamAV answers on this device, for the report's malware scan line.
pub(super) fn probe_clamav() {
    pagebara_thread::spawn("clamav-ping", move || {
        let running = clamd::available();
        super::post_act(move |_, s, ui| {
            ui.global::<SharingState>()
                .set_clamav(if running { 1 } else { 2 });
            sync(s, ui);
        });
    });
}

/// After a PDF opens: for the first few, a note under the shield says that it was checked
/// and nothing suspicious was found, so that the check is seen to happen.
pub(super) fn note_checked(app: &Rc<App>, s: &mut State, ui: &AppWindow) {
    if s.settings.system.security_notes >= CHECKED_NOTES {
        return;
    }
    let Some(t) = s.tab_ref() else { return };
    let current = t.security.generation == Some(t.session.generation());
    if t.security.verdict(current).0 != FINE {
        return;
    }
    s.settings.system.security_notes += 1;
    app.save_settings(s);
    ui.global::<SharingState>().set_checked_note(true);
    let weak = ui.as_weak();
    slint::Timer::single_shot(std::time::Duration::from_secs(4), move || {
        if let Some(ui) = weak.upgrade() {
            ui.global::<SharingState>().set_checked_note(false);
        }
    });
}

pub(super) fn sync(s: &mut State, ui: &AppWindow) {
    let g = ui.global::<SharingState>();
    g.set_scan_on_open(s.settings.system.scan_pdfs_on_open);
    let Some(t) = s.tab() else {
        g.set_security_issue("".into());
        g.set_security_level(CHECKING);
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
