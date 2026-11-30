//! Inspection and verified export of the document visible when the dialog opened.

pub(super) mod clamd;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use pagebara_app_core::{
    session::SaveMode,
    sharing::{self, Choices},
};
use pagebara_i18n::{tr, trn};
use slint::{ComponentHandle, ModelRc, VecModel};

use super::{App, State, pick};
use crate::{AppState, AppWindow, DialogKind, Mode, SharingRow, SharingState};

pub(super) fn sync_security(s: &mut State, ui: &AppWindow) {
    let g = ui.global::<SharingState>();
    if !s.dialog.sharing.belongs_to(s) {
        g.set_can_mark(false);
        if s.dialog.sharing.mark_generation != source(s) {
            g.set_mark_added(false);
        }
    }
    super::incoming::sync(s, ui);
}

#[derive(Debug, Default)]
pub(super) struct Sharing {
    request: u64,
    pub(super) report: String,
    stop: Option<Arc<AtomicBool>>,
    source: Option<(u64, u64)>,
    bounds: Vec<Option<[f64; 4]>>,
    selected_page: Option<usize>,
    mark_generation: Option<(u64, u64)>,
    pub(super) highlight: Option<(usize, [f64; 4])>,
    found: Choices,
    earlier: bool,
}

impl Sharing {
    pub(super) fn cancel(&mut self) {
        if let Some(stop) = self.stop.take() {
            stop.store(true, Ordering::Relaxed);
        }
    }

    pub(super) fn leave_page(&mut self, ui: &AppWindow) {
        self.selected_page = None;
        self.mark_generation = None;
        self.highlight = None;
        let g = ui.global::<SharingState>();
        g.set_review_label("".into());
        g.set_can_mark(false);
        g.set_mark_added(false);
    }

    pub(super) fn same_tab(&self, s: &State) -> bool {
        self.source
            .is_some_and(|(uid, _)| s.tab_ref().is_some_and(|t| t.uid == uid))
    }

    pub(super) fn belongs_to(&self, s: &State) -> bool {
        self.source.is_some() && self.source == source(s)
    }
}

fn source(s: &State) -> Option<(u64, u64)> {
    s.tab_ref().map(|t| (t.uid, t.session.generation()))
}

fn current(s: &State, ui: &AppWindow, request: u64) -> bool {
    ui.global::<AppState>().get_dialog() == DialogKind::Sharing
        && s.dialog.sharing.request == request
        && s.dialog.sharing.belongs_to(s)
}

// The temporary file lives beside the destination. Only a fully verified copy is published.
fn stage(out: &Path, bytes: &[u8]) -> Result<tempfile::NamedTempFile, String> {
    let mut tmp = tempfile::NamedTempFile::new_in(out.parent().unwrap_or(Path::new(".")))
        .map_err(|e| e.to_string())?;
    tmp.write_all(bytes)
        .and_then(|()| tmp.as_file().sync_all())
        .map_err(|e| e.to_string())?;
    Ok(tmp)
}

impl App {
    pub(super) fn inspect_sharing(self: &Rc<Self>, s: &mut State, ui: &AppWindow) {
        self.run_sharing(s, ui, false);
    }

    pub(super) fn run_sharing(self: &Rc<Self>, s: &mut State, ui: &AppWindow, scan: bool) {
        let g = ui.global::<SharingState>();
        let returning = s.dialog.sharing.selected_page.is_some() && s.dialog.sharing.same_tab(s);
        s.dialog.sharing.leave_page(ui);
        self.overlay_changed(s, ui);
        if !scan && returning && s.dialog.sharing.belongs_to(s) && g.get_report_ready() {
            return;
        }
        let Some(tab) = s.tab_ref() else { return };
        let doc = tab.session.doc().clone();
        s.dialog.sharing.cancel();
        let stop = Arc::new(AtomicBool::new(false));
        s.dialog.sharing.stop = Some(stop.clone());
        s.dialog.sharing.source = source(s);
        s.dialog.sharing.request += 1;
        let request = s.dialog.sharing.request;
        g.set_scroll_offset(0.0);
        g.set_warning("".into());
        g.set_rows(ModelRc::default());
        g.set_scan_summary("".into());
        g.set_has_attachments(false);
        g.set_summary(
            if scan {
                tr!("Scanning attachments with local ClamAV…")
            } else {
                tr!("Inspecting the document…")
            }
            .into(),
        );
        g.set_ready(false);
        g.set_report_ready(false);
        s.dialog.sharing.report.clear();
        g.set_signed(false);
        if !returning && !scan {
            g.set_metadata(true);
            g.set_actions(true);
            g.set_attachments(true);
        }
        pagebara_thread::spawn("inspect-sharing", move || {
            let stopped = || stop.load(Ordering::Relaxed);
            let mut clam = clamd::Scanner::new();
            let mut scan_bytes = |bytes: &[u8]| clam.scan(bytes, &stopped);
            let mut review =
                sharing::review_with_scanner(&doc, stopped, scan.then_some(&mut scan_bytes));
            if stop.load(Ordering::Relaxed) {
                return;
            }
            let json = review.json();
            let warning = review.export_warning();
            let scan_summary = if scan {
                tr!(
                    "Attachment scan · {} flagged · {} with no match · {} skipped",
                    review.malware_matches,
                    review.malware_no_match,
                    review.malware_skipped
                )
            } else {
                String::new()
            };
            let r = review.structure;
            let total = review.total + r.total;
            let shown = review.rows.len() + r.findings.len();
            let partial = !review.limits.is_empty();
            let attention_total = review.attention_total + r.security.len();
            review.rows.sort_by_key(|r| {
                (
                    !r.needs_attention(),
                    r.category != "redaction",
                    r.category != "link_label",
                )
            });
            let mut rows = Vec::new();
            let mut bounds = Vec::new();
            let mut last_group = None;
            let mut push = |group: &str,
                            label: String,
                            page: Option<usize>,
                            rect,
                            tool,
                            action: String,
                            can_mark: bool| {
                let heading = if last_group.as_deref() == Some(group) {
                    String::new()
                } else {
                    last_group = Some(group.to_owned());
                    group.to_owned()
                };
                bounds.push(rect);
                rows.push(SharingRow {
                    heading: heading.into(),
                    label: label.into(),
                    page: page.map_or(0, |p| (p + 1) as i32),
                    tool,
                    can_mark,
                    action: action.into(),
                });
            };
            let attention = tr!("Review before sharing");
            let inventory = tr!("Other document details");
            let security = tr!("Document security alerts");
            for alert in &r.security {
                push(
                    &security,
                    alert.detail.clone(),
                    None,
                    None,
                    0,
                    String::new(),
                    false,
                );
            }
            for row in review.rows {
                let (tool, action) = match row.category {
                    "redaction" => (6, tr!("Show redaction")),
                    "link_label" | "form_action" => (0, tr!("Show link")),
                    "qr_code" => (0, tr!("Show QR code")),
                    "comment" => (0, tr!("Show comment")),
                    "form_field" => (5, tr!("Show field")),
                    _ => (0, tr!("Show page")),
                };
                push(
                    if row.needs_attention() {
                        &attention
                    } else {
                        &inventory
                    },
                    row.label,
                    row.page.filter(|_| row.attachment.is_none()),
                    row.bounds,
                    tool,
                    action,
                    row.can_mark,
                );
            }
            for label in r.findings {
                push(&inventory, label, None, None, 0, String::new(), false);
            }
            let skipped = tr!("Skipped checks");
            for label in review.limits {
                push(&skipped, label, None, None, 0, String::new(), false);
            }
            super::post_act(move |_, s, ui| {
                if !current(s, ui, request) {
                    return;
                }
                let g = ui.global::<SharingState>();
                let summary = if r.incomplete.is_some() {
                    tr!("Partial inspection")
                } else if partial {
                    tr!(
                        "Partial content review · showing {} of {} findings.",
                        shown,
                        total
                    )
                } else if total == 0 {
                    tr!("No matching entries found.")
                } else if total > shown {
                    tr!("Showing {} of {} entries.", shown, total)
                } else if attention_total > 0 {
                    trn!(
                        "{n} finding needs a closer look.",
                        "{n} findings need a closer look.",
                        attention_total
                    )
                } else {
                    trn!("{n} entry found.", "{n} entries found.", total)
                };
                g.set_summary(summary.into());
                g.set_warning(warning.into());
                s.dialog.sharing.bounds = bounds;
                s.dialog.sharing.found = r.found;
                s.dialog.sharing.earlier = r.earlier;
                s.dialog.sharing.report = json;
                g.set_report_ready(true);
                g.set_signed(r.signed);
                g.set_has_attachments(r.found.attachments);
                g.set_scanned(scan);
                g.set_scan_summary(scan_summary.into());
                g.set_rows(ModelRc::new(VecModel::from(rows)));
                g.set_ready(r.incomplete.is_none());
                if let Some(reason) = r.incomplete {
                    ui.global::<AppState>()
                        .set_dialog_error(tr!("Inspection incomplete. {}", reason).into());
                }
            });
        });
    }

    pub(super) fn sharing_page(self: &Rc<Self>, s: &mut State, ui: &AppWindow, index: &str) {
        use slint::Model;
        if !current(s, ui, s.dialog.sharing.request) {
            return;
        }
        let Ok(index) = index.parse::<usize>() else {
            return;
        };
        let g = ui.global::<SharingState>();
        if !g.get_ready() {
            return;
        }
        let Some(row) = g.get_rows().row_data(index) else {
            return;
        };
        if row.page < 1 {
            return;
        }
        let page = (row.page - 1) as usize;
        let rect = s.dialog.sharing.bounds.get(index).copied().flatten();
        s.dialog.sharing.selected_page = Some(page);
        s.dialog.sharing.highlight = rect.map(|rect| (page, rect));
        g.set_review_label(row.label);
        g.set_can_mark(row.can_mark && rect.is_some());
        g.set_mark_added(false);
        let st = ui.global::<AppState>();
        st.set_dialog(DialogKind::None);
        if st.get_mode() == Mode::Organize {
            self.organize_done(s, ui);
        }
        super::reading::set_reflow(self, s, ui, false);
        let target = s
            .tab_ref()
            .and_then(|t| t.session.geoms.get(page))
            .zip(rect)
            .map(|(geom, rect)| geom.rect_to_view(rect));
        self.jump_to_point(
            s,
            ui,
            page,
            target.map(|r| (r[1] - 36.0).max(0.0)),
            target.map(|r| r[0] + r[2] / 2.0),
        );
        // Entering Redact normally marks a text selection. Locating a finding is read-only.
        if let Some(t) = s.tab() {
            t.text_sel = None;
        }
        st.set_tool(row.tool);
        self.tool_changed(s, ui);
        self.overlay_changed(s, ui);
    }

    pub(super) fn mark_sharing(self: &Rc<Self>, s: &mut State, ui: &AppWindow) {
        let g = ui.global::<SharingState>();
        if !g.get_can_mark() || !s.dialog.sharing.belongs_to(s) {
            return;
        }
        let Some((page, rect)) = s.dialog.sharing.highlight else {
            return;
        };
        if self.mark_pdf_area(s, ui, page, rect) {
            s.dialog.sharing.mark_generation = source(s);
            g.set_can_mark(false);
            g.set_mark_added(true);
            g.set_review_label(
                tr!("Area marked for redaction. Review the mark before applying it.").into(),
            );
        }
    }

    pub(super) fn save_sharing(self: &Rc<Self>, s: &mut State, ui: &AppWindow) {
        let request = s.dialog.sharing.request;
        let g = ui.global::<SharingState>();
        if !current(s, ui, request) {
            return self.inspect_sharing(s, ui);
        }
        if !g.get_ready() {
            return;
        }
        let Some(tab) = s.tab_ref() else { return };
        let job = tab.session.save_job(PathBuf::new(), SaveMode::Compact);
        if !job.doc.permissions().modify && !job.doc.is_owner() {
            return self.ask_owner_password(
                s,
                ui,
                &tr!("Cleaning this document requires permission to modify it."),
            );
        }
        let choices = Choices {
            metadata: g.get_metadata(),
            actions: g.get_actions(),
            attachments: g.get_attachments(),
        };
        let found = s.dialog.sharing.found;
        let mut removed = Vec::new();
        if choices.metadata && found.metadata {
            removed.push(tr!("Document metadata"));
        }
        if choices.actions && found.actions {
            removed.push(tr!("Scripts and external actions, including web links"));
        }
        if choices.attachments && found.attachments {
            removed.push(tr!("Embedded files and attachment references"));
        }
        if s.dialog.sharing.earlier {
            removed.push(tr!("Earlier revisions"));
        }
        let receipt = if removed.is_empty() {
            tr!("No entries matched the selected removal options.")
        } else {
            tr!(
                "Verified removal of the following categories: {}",
                removed.join(", ")
            )
        };
        let warning = g.get_warning();
        let name = pick::derived_name(&tab.session.title(), "cleaned");
        let near = tab.session.path.clone();
        pick::save_pdf(
            self,
            &tr!("Save copy"),
            near,
            &name,
            move |_, s, ui, out| {
                if !current(s, ui, request) || !ui.global::<SharingState>().get_ready() {
                    return;
                }
                ui.global::<SharingState>().set_ready(false);
                ui.global::<SharingState>()
                    .set_summary(tr!("Cleaning and verifying the copy…").into());
                ui.global::<AppState>().set_dialog_error("".into());
                pagebara_thread::spawn("clean-copy", move || {
                    let result = sharing::clean(&job.doc, choices, &job.passwords)
                        .and_then(|doc| stage(&out, doc.source()));
                    super::post_act(move |app, s, ui| {
                        if !current(s, ui, request) {
                            return;
                        }
                        let result = result.and_then(|tmp| {
                            tmp.persist_noclobber(&out).map_err(|e| {
                                if e.error.kind() == std::io::ErrorKind::AlreadyExists {
                                    tr!("That file already exists. Choose a new filename.")
                                } else {
                                    e.to_string()
                                }
                            })
                        });
                        match result {
                            Ok(_) => {
                                let mut details = tr!("Saved to {}.\n{}", out.display(), receipt);
                                if !warning.is_empty() {
                                    details.push_str("\n\n");
                                    details.push_str(&warning);
                                }
                                app.show_message(s, ui, &tr!("Copy saved"), &details);
                            }
                            Err(e) => {
                                ui.global::<SharingState>()
                                    .set_summary(tr!("The copy was not saved.").into());
                                ui.global::<SharingState>().set_ready(true);
                                ui.global::<AppState>().set_dialog_error(e.into());
                            }
                        }
                    });
                });
            },
        );
    }
}
