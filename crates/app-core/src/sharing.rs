//! Local inspection of PDF dictionaries before sharing. Attachment contents and visible
//! page contents are outside the inspection. Object numbers refer to the inspected file.

use std::collections::HashSet;

use pagebara_i18n::tr;
use pagebara_redact::{
    Sanitize,
    resource_names::{DictionaryRole, ResourceMaps},
};
use pagebara_syntax::{Dict, Document, Object, SaveOptions};

mod review;
pub use review::{AttachmentScanner, Review, ReviewRow, ScanResult, review, review_with_scanner};

const MAX_VALUES: usize = 1_000_000;
const MAX_OBJECTS: usize = 100_000;
const MAX_ROWS: usize = 80;
/// The priority of an alert about something the PDF asks for when it opens.
const OPEN_PRIORITY: u8 = 4;

#[derive(Clone, Copy, Debug, Default)]
pub struct Choices {
    pub metadata: bool,
    pub actions: bool,
    pub attachments: bool,
}

#[derive(Debug, Default)]
pub struct Inspection {
    pub findings: Vec<String>,
    /// Distinct active-content alerts, with higher-priority triggers first.
    pub security: Vec<SecurityAlert>,
    pub total: usize,
    finding_objects: Vec<u32>,
    pub found: Choices,
    pub signed: bool,
    pub earlier: bool,
    pub incomplete: Option<String>,
    resource_maps: ResourceMaps,
    metadata_refs: HashSet<u32>,
    attachment_refs: HashSet<u32>,
    files: Vec<(String, pagebara_syntax::ObjRef)>,
    omitted_files: bool,
    web_links: HashSet<String>,
}

/// The part of the security report an alert belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlertKind {
    /// JavaScript, which Pagebara never runs.
    Script,
    /// Opening a website or another file, sending form data or playing media.
    Action,
    /// A link with an address Pagebara does not open.
    Link,
    /// An attachment named like a program or a script.
    Attachment,
}

#[derive(Debug)]
pub struct SecurityAlert {
    priority: u8,
    pub kind: AlertKind,
    /// The PDF asks for it as soon as it opens.
    pub on_open: bool,
    /// The shorter finding that this detail explains, such as "JavaScript action".
    general: Option<String>,
    /// What Pagebara did or found when opening the PDF.
    pub title: String,
    /// What the PDF contains, also used when inspecting a file before sharing.
    pub detail: String,
}

impl Inspection {
    /// The number of distinct web addresses that links and actions point to.
    pub fn web_links(&self) -> usize {
        self.web_links.len()
    }

    /// The number of attached files found, and whether there were more than were listed.
    pub fn attachments(&self) -> (usize, bool) {
        (self.files.len(), self.omitted_files)
    }

    fn alert(
        &mut self,
        priority: u8,
        kind: AlertKind,
        title: String,
        detail: String,
        general: Option<&str>,
    ) {
        if self
            .security
            .iter()
            .any(|a| a.detail == detail || a.general.as_deref() == Some(&detail))
        {
            return;
        }
        if let Some(general) = general {
            self.security.retain(|a| a.detail != general);
        }
        let index = self.security.partition_point(|a| a.priority >= priority);
        if index < MAX_ROWS {
            self.security.insert(
                index,
                SecurityAlert {
                    priority,
                    kind,
                    on_open: priority == OPEN_PRIORITY,
                    general: general.map(str::to_owned),
                    title,
                    detail,
                },
            );
            self.security.truncate(MAX_ROWS);
        }
    }

    fn add(&mut self, object: u32, label: String) {
        self.total += 1;
        if self.findings.len() < MAX_ROWS {
            self.finding_objects.push(object);
            self.findings.push(if object == 0 {
                label
            } else {
                tr!("Object {} · {}", object, label)
            });
        }
    }
}

#[derive(Clone, Copy)]
enum Action {
    Web,
    BlockedWeb,
    Script,
    File,
    FormData,
    Media,
}

#[derive(Clone, Copy)]
enum Trigger<'a> {
    Open,
    Event(&'a str),
    Widget,
    Unspecified,
}

impl Trigger<'_> {
    fn describe(self, action: &str) -> String {
        match self {
            Self::Open => tr!("{} · When this PDF opens", action),
            Self::Widget => tr!("{} · When you activate a form field", action),
            Self::Event(event) => tr!("{} · {}", action, event),
            Self::Unspecified => action.to_owned(),
        }
    }

    fn alert(self, report: &mut Inspection, kind: Action, action: &str) {
        let priority = match self {
            Self::Open => OPEN_PRIORITY,
            Self::Event(_) => 3,
            Self::Widget => 2,
            Self::Unspecified => 1,
        };
        let title = match (kind, self) {
            (Action::Script, Self::Open) => tr!("JS action blocked"),
            (Action::Script, _) => tr!("JavaScript found"),
            (Action::Web, Self::Open) => tr!("Automatic link blocked"),
            (Action::BlockedWeb, _) => tr!("Link blocked"),
            _ => action.to_owned(),
        };
        let group = match kind {
            Action::Script => AlertKind::Script,
            Action::BlockedWeb => AlertKind::Link,
            _ => AlertKind::Action,
        };
        let general = (!matches!(self, Self::Unspecified)).then_some(action);
        report.alert(priority, group, title, self.describe(action), general);
    }
}

fn external_action(doc: &Document, d: &Dict) -> Option<Action> {
    // A structure element can use an action name as a role.
    if conflicting_action_type(doc, d) {
        return None;
    }
    action_kind(doc, d)
}

fn conflicting_action_type(doc: &Document, d: &Dict) -> bool {
    doc.get_in(d, b"Type")
        .as_name()
        .is_some_and(|ty| ty != b"Action")
}

fn action_kind(doc: &Document, d: &Dict) -> Option<Action> {
    Some(match doc.get_in(d, b"S").as_name()? {
        b"URI"
            if doc
                .get_in(d, b"URI")
                .as_string()
                .and_then(|v| std::str::from_utf8(v).ok())
                .and_then(crate::web_link::parse)
                .is_none() =>
        {
            Action::BlockedWeb
        }
        b"URI" => Action::Web,
        b"JavaScript" => Action::Script,
        b"Launch" | b"GoToR" | b"GoToE" => Action::File,
        b"Thread" if d.contains(b"F") => Action::File,
        b"ImportData" | b"SubmitForm" => Action::FormData,
        b"RichMediaExecute" | b"Rendition" | b"Movie" | b"Sound" => Action::Media,
        _ => return None,
    })
}

fn action_label(doc: &Document, d: &Dict, kind: Action) -> String {
    match kind {
        Action::Web => {
            let dest = doc.get_in(d, b"URI");
            match dest
                .as_string()
                .and_then(|s| std::str::from_utf8(s).ok())
                .and_then(crate::web_link::parse)
            {
                Some(url) => tr!("Web link to {}", url.host_str().unwrap_or_default()),
                None => tr!("This link has an unsupported or unreadable address."),
            }
        }
        Action::BlockedWeb => tr!("This link has an unsupported or unreadable address."),
        Action::Script => tr!("JavaScript action"),
        Action::File => tr!("Link to another file"),
        Action::FormData if doc.get_in(d, b"S").as_name() == Some(b"SubmitForm") => {
            let file = doc.get_in(d, b"F");
            let address = file.as_dict().map(|spec| doc.get_in(spec, b"F"));
            let raw = address.as_deref().unwrap_or(&file);
            match raw
                .as_string()
                .and_then(|v| std::str::from_utf8(v).ok())
                .and_then(crate::web_link::parse)
            {
                Some(url) => tr!(
                    "Request to send form data to {}",
                    url.host_str().unwrap_or_default()
                ),
                None => tr!("Request to send form data to a local or unrecognized address"),
            }
        }
        Action::FormData => tr!("Request to load form data"),
        Action::Media => tr!("Media action"),
    }
}

// Collect indirect references inside a direct value without copying stream data.
fn collect_refs(
    value: &Object,
    refs: &mut impl Extend<u32>,
    depth: usize,
    remaining: &mut usize,
) -> bool {
    if depth > 128 || *remaining == 0 {
        return false;
    }
    *remaining -= 1;
    match value {
        Object::Ref(r) => {
            refs.extend([r.num]);
            true
        }
        Object::Array(a) => a
            .iter()
            .all(|v| collect_refs(v, refs, depth + 1, remaining)),
        Object::Dict(d) => d
            .iter()
            .all(|(_, v)| collect_refs(v, refs, depth + 1, remaining)),
        // The stream's data is in this object. Its length and filter parameters may
        // be shared by unrelated streams.
        _ => true,
    }
}

// A follow-up action inherits the event that started the chain, including when the
// first action was ordinary page navigation. Stop following cycles and charge each edge.
fn audit_next(
    doc: &Document,
    first: &Dict,
    trigger: Trigger<'_>,
    report: &mut Inspection,
    left: &mut usize,
) -> bool {
    let Some(next) = first.get(b"Next") else {
        return true;
    };
    let mut chain = TriggeredActions {
        doc,
        trigger,
        seen: HashSet::new(),
        report,
        left,
    };
    chain.visit(next, 0)
}

struct TriggeredActions<'a> {
    doc: &'a Document,
    trigger: Trigger<'a>,
    seen: HashSet<pagebara_syntax::ObjRef>,
    report: &'a mut Inspection,
    left: &'a mut usize,
}

impl TriggeredActions<'_> {
    fn visit(&mut self, value: &Object, depth: usize) -> bool {
        if *self.left == 0 || depth > 128 {
            return false;
        }
        *self.left -= 1;
        if value.as_objref().is_some_and(|id| !self.seen.insert(id)) {
            return true;
        }
        let obj = self.doc.resolve(value);
        if let Some(a) = obj.as_array() {
            return a.iter().all(|v| self.visit(v, depth + 1));
        }
        let Some(d) = obj.as_dict() else { return true };
        if let Some(kind) = action_kind(self.doc, d) {
            self.trigger
                .alert(self.report, kind, &action_label(self.doc, d, kind));
        }
        d.get(b"Next").is_none_or(|v| self.visit(v, depth + 1))
    }
}

fn inspect_dict(
    doc: &Document,
    d: &Dict,
    n: u32,
    report: &mut Inspection,
    remaining: &mut usize,
) -> bool {
    for key in [b"Metadata".as_slice(), b"PieceInfo", b"EF"] {
        if let Some(value) = d.get(key) {
            let refs = if key == b"EF" {
                &mut report.attachment_refs
            } else {
                &mut report.metadata_refs
            };
            if !collect_refs(value, refs, 0, remaining) {
                return false;
            }
        }
    }
    if let Some(kind) = external_action(doc, d) {
        report.found.actions = true;
        if matches!(kind, Action::Web)
            && report.web_links.len() < MAX_OBJECTS
            && let Some(uri) = doc.get_in(d, b"URI").as_string()
        {
            report
                .web_links
                .insert(String::from_utf8_lossy(uri).into_owned());
        }
        let label = action_label(doc, d, kind);
        if !matches!(kind, Action::Web) {
            Trigger::Unspecified.alert(report, kind, &label);
        }
        report.add(n, label);
    }
    let ty = doc.get_in(d, b"Type");
    let sub = doc.get_in(d, b"Subtype");
    if d.contains(b"AA") {
        report.found.actions = true;
        report.add(n, tr!("Event actions"));
        let events = doc.get_in(d, b"AA");
        if let Some(events) = events.as_dict() {
            for (key, v) in events.iter() {
                if *remaining == 0 {
                    return false;
                }
                *remaining -= 1;
                let event = match key.as_bytes() {
                    b"PO" | b"O" => tr!("When the page opens"),
                    b"PC" | b"C" if ty.as_name() == Some(b"Page") || key.as_bytes() == b"PC" => {
                        tr!("When you leave the page")
                    }
                    b"U" => tr!("When you release the mouse or lift your finger"),
                    b"D" => tr!("When you press or tap"),
                    b"E" => tr!("When the pointer moves over the item"),
                    b"X" => tr!("When the pointer leaves the item"),
                    b"Fo" => tr!("When the item gets focus"),
                    b"Bl" => tr!("When focus leaves the item"),
                    b"WC" => tr!("Before you close the PDF"),
                    b"WS" => tr!("Before you save"),
                    b"DS" => tr!("After you save"),
                    b"WP" => tr!("Before you print"),
                    b"DP" => tr!("After you print"),
                    b"K" => tr!("When you type in the field"),
                    b"V" => tr!("When the field value is checked"),
                    b"C" => tr!("When the field value is calculated"),
                    b"F" => tr!("When the field value is formatted"),
                    _ => continue,
                };
                if let Some(a) = doc.resolve(v).as_dict() {
                    let trigger = Trigger::Event(&event);
                    if !audit_next(doc, a, trigger, report, remaining) {
                        return false;
                    }
                    if let Some(kind) = action_kind(doc, a) {
                        let label = action_label(doc, a, kind);
                        trigger.alert(report, kind, &label);
                        report.add(n, trigger.describe(&label));
                    }
                }
            }
        }
    }
    // Readers use the action subtype at these entries even when its optional /Type is wrong.
    // Objects with a matching /Type already get their own finding during the object walk.
    let mut inspect_edge = |value: &Object, on_open: bool, widget: bool| {
        if *remaining == 0 {
            return false;
        }
        *remaining -= 1;
        let action = doc.resolve(value);
        let trigger = if on_open {
            Trigger::Open
        } else if widget {
            Trigger::Widget
        } else {
            Trigger::Unspecified
        };
        if (on_open || widget)
            && let Some(a) = action.as_dict()
            && !audit_next(doc, a, trigger, report, remaining)
        {
            return false;
        }
        if let Some(a) = action.as_dict()
            && (on_open || widget || conflicting_action_type(doc, a))
            && let Some(kind) = action_kind(doc, a)
        {
            report.found.actions = true;
            let label = action_label(doc, a, kind);
            if on_open || !matches!(kind, Action::Web) {
                trigger.alert(report, kind, &label);
            }
            report.add(n, trigger.describe(&label));
        }
        true
    };
    for key in [b"A".as_slice(), b"PA", b"OpenAction"] {
        if (key != b"A" || ty.as_name() != Some(b"StructElem"))
            && let Some(value) = d.get(key)
            && !inspect_edge(
                value,
                key == b"OpenAction",
                key == b"A" && sub.as_name() == Some(b"Widget"),
            )
        {
            return false;
        }
    }
    if d.contains(b"S")
        && let Some(next) = d.get(b"Next")
    {
        match &*doc.resolve(next) {
            Object::Array(chain) if !chain.iter().all(|a| inspect_edge(a, false, false)) => {
                return false;
            }
            Object::Dict(_) if !inspect_edge(next, false, false) => return false,
            _ => {}
        }
    }
    if ty.as_name() == Some(b"Catalog") {
        let names = doc.get_in(d, b"Names");
        if let Some(nd) = names.as_dict() {
            if nd.contains(b"JavaScript") {
                report.found.actions = true;
                report.alert(
                    1,
                    AlertKind::Script,
                    tr!("JavaScript found"),
                    tr!("This PDF lists document scripts."),
                    None,
                );
                report.add(n, tr!("Document scripts"));
            }
            if nd.contains(b"EmbeddedFiles") {
                report.found.attachments = true;
                report.add(n, tr!("Attachment list"));
            }
        }
    }
    if ty.as_name() == Some(b"EmbeddedFile")
        || sub.as_name() == Some(b"FileAttachment")
        || d.contains(b"EF")
        || d.contains(b"AF")
    {
        report.found.attachments = true;
        let label = if ty.as_name() == Some(b"EmbeddedFile") {
            tr!("Embedded file data")
        } else if d.contains(b"EF") {
            let filename = d.get(b"UF").or_else(|| d.get(b"F")).map(|v| doc.resolve(v));
            let raw_name = filename.as_deref().and_then(Object::as_string);
            if raw_name.is_some_and(|s| s.len() > 512) {
                report.incomplete = Some(tr!("An attachment name exceeded the inspection limit."));
            }
            let name = raw_name
                .filter(|s| !s.is_empty() && s.len() <= 512)
                .map(|s| review::display_name(&crate::text::decode(s)))
                .unwrap_or_default();
            if name.rsplit_once('.').is_some_and(|(_, ext)| {
                matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "exe"
                        | "dll"
                        | "scr"
                        | "msi"
                        | "com"
                        | "bat"
                        | "cmd"
                        | "ps1"
                        | "vbs"
                        | "js"
                        | "jse"
                        | "sh"
                        | "command"
                        | "lnk"
                        | "app"
                        | "jar"
                        | "hta"
                )
            }) {
                report.alert(
                    2,
                    AlertKind::Attachment,
                    tr!("Check this attachment"),
                    tr!(
                        "“{}” has a file extension used by programs or scripts.",
                        name
                    ),
                    None,
                );
            }
            let ef = doc.get_in(d, b"EF");
            let mut distinct = HashSet::new();
            if let Some(ef) = ef.as_dict() {
                for (_, target) in ef.iter() {
                    if let Some(id) = target.as_objref() {
                        if distinct.insert(id) {
                            if report.files.len() < review::MAX_ITEMS {
                                report.files.push((name.clone(), id));
                            } else {
                                report.omitted_files = true;
                            }
                        }
                    } else {
                        report.omitted_files = true;
                    }
                }
            } else {
                report.omitted_files = true;
            }
            if name.is_empty() {
                tr!("Attached file")
            } else {
                tr!("Attached file · {}", name)
            }
        } else {
            tr!("Attachment reference")
        };
        report.add(n, label);
    }
    if d.contains(b"Metadata") || d.contains(b"PieceInfo") || ty.as_name() == Some(b"Metadata") {
        report.found.metadata = true;
        report.add(n, tr!("Metadata or private application data"));
    }
    if d.contains(b"ByteRange") || matches!(ty.as_name(), Some(b"Sig" | b"DocTimeStamp")) {
        report.signed = true;
        report.add(n, tr!("Digital signature entry"));
    }
    true
}

fn visit(
    doc: &Document,
    value: &Object,
    n: u32,
    role: DictionaryRole,
    depth: usize,
    remaining: &mut usize,
    report: &mut Inspection,
) -> bool {
    if depth > 128 || *remaining == 0 {
        return false;
    }
    *remaining -= 1;
    let d = match value {
        Object::Array(a) => {
            return a.iter().all(|v| {
                visit(
                    doc,
                    v,
                    n,
                    DictionaryRole::Object,
                    depth + 1,
                    remaining,
                    report,
                )
            });
        }
        Object::Dict(d) => d,
        Object::Stream(s) => &s.dict,
        // The indexed object will be visited once in the outer loop.
        Object::Ref(r) => {
            if doc.reference(r.num).is_none() {
                report.incomplete = Some(tr!("One or more objects could not be read."));
            } else if report.resource_maps.role(r.num) != role {
                report.incomplete = Some(tr!(
                    "A resource dictionary is also used for a different purpose."
                ));
            }
            return true;
        }
        _ => return true,
    };
    (role == DictionaryRole::Names || inspect_dict(doc, d, n, report, remaining))
        && d.iter().all(|(k, v)| {
            visit(
                doc,
                v,
                n,
                role.child(k.as_bytes()),
                depth + 1,
                remaining,
                report,
            )
        })
}

pub fn inspect(doc: &Document) -> Inspection {
    let mut r = Inspection::default();
    let mut remaining = MAX_VALUES;
    if let Some(info) = doc.trailer().get(b"Info") {
        r.found.metadata = true;
        r.add(0, tr!("Document information"));
        if !collect_refs(info, &mut r.metadata_refs, 0, &mut remaining) {
            r.incomplete = Some(tr!("Inspection reached its processing limit."));
            return r;
        }
    }
    let numbers = doc.object_numbers();
    if numbers.len() > MAX_OBJECTS {
        r.incomplete = Some(tr!("Inspection reached the object limit."));
        return r;
    }
    let Some(maps) = ResourceMaps::find(doc, &numbers, MAX_VALUES) else {
        r.incomplete = Some(tr!("Inspection reached its processing limit."));
        return r;
    };
    r.resource_maps = maps;
    for (_, value) in doc.trailer().iter() {
        if !visit(
            doc,
            value,
            0,
            DictionaryRole::Object,
            0,
            &mut remaining,
            &mut r,
        ) {
            r.incomplete = Some(tr!("Inspection reached its processing limit."));
            return r;
        }
    }
    let mut unnamed = Vec::new();
    for n in numbers {
        let Some(o) = doc.reference(n).and_then(|id| doc.get(id)) else {
            r.incomplete = Some(tr!("One or more objects could not be read."));
            continue;
        };
        if let Some(stream) = o.as_stream()
            && doc.get_in(&stream.dict, b"Type").as_name() == Some(b"EmbeddedFile")
            && let Some(id) = doc.reference(n)
        {
            if unnamed.len() < review::MAX_ITEMS {
                unnamed.push(id);
            } else {
                r.omitted_files = true;
            }
        }
        if !visit(
            doc,
            &o,
            n,
            r.resource_maps.role(n),
            0,
            &mut remaining,
            &mut r,
        ) {
            r.incomplete = Some(tr!("Inspection reached its processing limit."));
            break;
        }
    }
    for id in unnamed {
        if !r.files.iter().any(|(_, existing)| *existing == id) {
            if r.files.len() < review::MAX_ITEMS {
                r.files.push((String::new(), id));
            } else {
                r.omitted_files = true;
            }
        }
    }
    match doc.has_previous_revision() {
        Some(true) => {
            r.earlier = true;
            r.add(0, tr!("The file contains an earlier revision."));
        }
        None => {
            r.incomplete = Some(tr!(
                "The document structure or revision history could not be fully read."
            ))
        }
        Some(false) => {}
    }
    r
}

/// Neutralizes external action dictionaries, including direct dictionaries in action chains.
/// Attachment payloads and metadata go through the existing sanitiser and compact writer.
fn remove_actions(doc: &Document, obj: &mut Object, role: DictionaryRole) -> bool {
    let d = match obj {
        Object::Array(a) => {
            let mut changed = false;
            for v in a {
                changed |= remove_actions(doc, v, DictionaryRole::Object);
            }
            return changed;
        }
        Object::Dict(d) => d,
        Object::Stream(s) => &mut s.dict,
        _ => return false,
    };
    if role == DictionaryRole::Names {
        let mut changed = false;
        for (k, v) in &mut d.0 {
            changed |= remove_actions(doc, v, role.child(k.as_bytes()));
        }
        return changed;
    }
    if external_action(doc, d).is_some() {
        *obj = Object::Null;
        return true;
    }
    let external = |o: &Object| {
        doc.resolve(o)
            .as_dict()
            .is_some_and(|a| action_kind(doc, a).is_some())
    };
    let mut changed = d.remove(b"AA").is_some();
    for k in [b"A".as_slice(), b"OpenAction", b"PA", b"Next"] {
        if (k != b"A" || doc.get_in(d, b"Type").as_name() != Some(b"StructElem"))
            && (k != b"Next" || d.contains(b"S"))
            && d.get(k).is_some_and(external)
        {
            d.remove(k);
            changed = true;
        }
    }
    if d.contains(b"S")
        && let Some(next) = d.get(b"Next").map(|o| doc.resolve(o))
        && let Some(chain) = next.as_array()
        && chain.iter().any(external)
    {
        let keep: Vec<_> = chain.iter().filter(|a| !external(a)).cloned().collect();
        if keep.is_empty() {
            d.remove(b"Next");
        } else {
            d.set(b"Next", keep);
        }
        changed = true;
    }
    for (k, v) in &mut d.0 {
        changed |= remove_actions(doc, v, role.child(k.as_bytes()));
    }
    changed
}

// A second reference can keep an untyped attachment or an information string alive after
// its identifying entry was removed. Check source object numbers before the writer reuses any.
fn payloads_removed(src: &Document, compact: &Document, roots: HashSet<u32>) -> bool {
    let mut pending: Vec<_> = roots.into_iter().collect();
    let mut seen = HashSet::new();
    let mut remaining = MAX_VALUES;
    while let Some(n) = pending.pop() {
        if !seen.insert(n) {
            continue;
        }
        if compact.reference(n).is_some() {
            return false;
        }
        let Some(obj) = src.reference(n).and_then(|r| src.get(r)) else {
            return false;
        };
        if !collect_refs(&obj, &mut pending, 0, &mut remaining) {
            return false;
        }
    }
    true
}

/// Returns a reopened copy after verifying the rewrite and its selected removals.
pub fn clean(doc: &Document, choices: Choices, passwords: &[String]) -> Result<Document, String> {
    if !doc.permissions().modify && !doc.is_owner() {
        return Err(tr!(
            "The owner password is required to clean this document."
        ));
    }
    let original = inspect(doc);
    if let Some(reason) = original.incomplete {
        return Err(reason);
    }
    let mut copy = doc.clone();
    let opts = Sanitize {
        metadata: choices.metadata,
        javascript: choices.actions,
        embedded_files: choices.attachments,
        ..Sanitize::none()
    };
    if choices.actions {
        for n in doc.object_numbers() {
            if let Some(id) = doc.reference(n)
                && let Some(obj) = doc.get(id)
            {
                let mut value = (*obj).clone();
                if remove_actions(doc, &mut value, original.resource_maps.role(n)) {
                    copy.set(id, value);
                }
            }
        }
    }
    pagebara_redact::sanitize(&mut copy, &opts);
    pagebara_pages::compact(&mut copy);
    let mut removed = HashSet::new();
    if choices.metadata {
        removed.extend(original.metadata_refs);
    }
    if choices.attachments {
        removed.extend(original.attachment_refs);
    }
    if !payloads_removed(doc, &copy, removed) {
        return Err(tr!(
            "The rewritten file failed verification. No copy was saved."
        ));
    }
    let bytes = copy
        .save_full_with(&SaveOptions::compact())
        .map_err(|e| e.to_string())?;
    let reopened = crate::session::reopen(bytes, passwords)
        .ok_or_else(|| tr!("The rewritten file could not be opened for verification."))?;
    let checked = inspect(&reopened);
    if let Some(reason) = checked.incomplete {
        return Err(reason);
    }
    if checked.earlier
        || pagebara_pages::PageTree::load(&reopened).len()
            != pagebara_pages::PageTree::load(doc).len()
        || (choices.actions && checked.found.actions)
        || (choices.attachments && checked.found.attachments)
        || (choices.metadata && checked.found.metadata)
        || reopened.is_encrypted() != doc.trailer().contains(b"Encrypt")
    {
        return Err(tr!(
            "The rewritten file failed verification. No copy was saved."
        ));
    }
    Ok(reopened)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_pdf;

    fn sample() -> Document {
        Document::open(test_pdf::classic(&[
            "<</Type/Catalog/Pages 2 0 R/Names<</EmbeddedFiles 6 0 R>>/OpenAction 7 0 R>>",
            "<</Type/Pages/Kids[3 0 R]/Count 1>>",
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 100 100]/Annots[4 0 R]>>",
            "<</Type/Annot/Subtype/Link/Rect[0 0 10 10]/A<</S/URI/URI(https://example.org/)>>>>",
            "<</Type/Filespec/F(note.txt)/EF<</F 8 0 R>>>>",
            "<</Names[(note.txt)5 0 R]>>",
            "<</S/JavaScript/JS( )>>",
            "<</Type/EmbeddedFile/Length 6>>stream\ninside\nendstream",
            "<</Author(Sample Author)>>",
        ],1)).unwrap()
    }

    #[test]
    fn audit_distinguishes_automatic_chains_form_triggers_and_ordinary_navigation() {
        let ordinary=Document::open(test_pdf::classic(&[
            "<</Type/Catalog/Pages 2 0 R/OpenAction[3 0 R/Fit]>>","<</Type/Pages/Kids[3 0 R]/Count 1>>",
            "<</Type/Page/Parent 2 0 R/Annots[<</Subtype/Link/A<</S/URI/URI(https://example.org/)>>>>]>>","<<>>"
        ],1)).unwrap();
        assert!(inspect(&ordinary).security.is_empty());
        let linked = Document::open(test_pdf::classic(
            &[
                "<</Type/Catalog/Pages 2 0 R/OpenAction<</S/GoTo/D[3 0 R/Fit]/Next[4 0 R]>>>>",
                "<</Type/Pages/Kids[3 0 R]/Count 1>>",
                "<</Type/Page/Parent 2 0 R/Annots[<</Subtype/Widget/FT/Btn/A 4 0 R>>]>>",
                "<</S/JavaScript/JS( )/Next 4 0 R>>",
                "<<>>",
            ],
            1,
        ))
        .unwrap();
        let r = inspect(&linked);
        assert!(r.incomplete.is_none());
        assert_eq!(r.security[0].title, "JS action blocked");
        assert_eq!(
            r.security[0].detail,
            "JavaScript action · When this PDF opens"
        );
        assert!(r.security.iter().any(|a| a.title == "JavaScript found"
            && a.detail == "JavaScript action · When you activate a form field"));
    }

    #[test]
    fn a_trigger_explains_the_action_once_in_either_visit_order() {
        for triggers in [
            [Trigger::Open, Trigger::Unspecified],
            [Trigger::Unspecified, Trigger::Open],
        ] {
            let mut report = Inspection::default();
            for trigger in triggers {
                trigger.alert(&mut report, Action::Script, "JavaScript action");
            }
            assert_eq!(report.security.len(), 1);
            assert_eq!(report.security[0].title, "JS action blocked");
            assert_eq!(
                report.security[0].detail,
                "JavaScript action · When this PDF opens"
            );
        }
    }

    #[test]
    fn incoming_alerts_flag_blocked_destinations_and_executable_names() {
        let filename = format!(
            "<</Type/Filespec/F({}appendix.Ps1)/EF<</F 5 0 R>>>>",
            "a".repeat(170)
        );
        let doc = Document::open(test_pdf::classic(&[
            "<</Type/Catalog/Pages 2 0 R>>",
            "<</Type/Pages/Kids[3 0 R]/Count 1>>",
            "<</Type/Page/Parent 2 0 R/Annots[<</Subtype/Link/A<</S/URI/URI(file:///example)>>>>]>>",
            &filename,
            "<</Type/EmbeddedFile/Length 0>>stream\n\nendstream",
        ], 1)).unwrap();
        let report = inspect(&doc);
        assert!(
            report.security.iter().any(
                |a| a.title == "Link blocked" && a.detail.contains("unsupported or unreadable")
            )
        );
        assert!(
            report
                .security
                .iter()
                .any(|a| a.title == "Check this attachment" && a.detail.contains("appendix.Ps1"))
        );
        let kinds: Vec<_> = report.security.iter().map(|a| a.kind).collect();
        assert!(kinds.contains(&AlertKind::Link) && kinds.contains(&AlertKind::Attachment));
        assert_eq!(report.attachments(), (1, false));
        assert_eq!(report.web_links(), 0);
    }

    #[test]
    fn web_links_are_counted_once_per_address() {
        let doc = Document::open(test_pdf::classic(
            &[
                "<</Type/Catalog/Pages 2 0 R/OpenAction<</S/JavaScript/JS(1)>>>>",
                "<</Type/Pages/Kids[3 0 R]/Count 1>>",
                "<</Type/Page/Parent 2 0 R/Annots[\
             <</Subtype/Link/A<</S/URI/URI(https://example.org/a)>>>>\
             <</Subtype/Link/A<</S/URI/URI(https://example.org/a)>>>>\
             <</Subtype/Link/A<</S/URI/URI(https://example.org/b)>>>>]>>",
            ],
            1,
        ))
        .unwrap();
        let report = inspect(&doc);
        assert_eq!(report.web_links(), 2);
        assert_eq!(report.attachments(), (0, false));
        assert_eq!(report.security[0].kind, AlertKind::Script);
    }

    #[test]
    fn verified_copy_removes_selected_entries_and_old_revisions() {
        let mut src = sample();
        let mut cat = src.catalog().unwrap().as_dict().unwrap().clone();
        cat.set(b"Lang", Object::string(b"en"));
        src.set(
            src.trailer().get(b"Root").unwrap().as_objref().unwrap(),
            cat,
        );
        let src = Document::open(src.save_incremental().unwrap()).unwrap();
        let r = inspect(&src);
        assert!(
            r.incomplete.is_none()
                && r.earlier
                && r.found.actions
                && r.found.attachments
                && r.found.metadata
        );
        assert!(r.findings.iter().any(|s| s.contains("example.org")));
        let doc = clean(
            &src,
            Choices {
                actions: true,
                attachments: true,
                metadata: true,
            },
            &[],
        )
        .unwrap();
        assert_eq!(pagebara_pages::PageTree::load(&doc).len(), 1);
        assert_eq!(inspect(&doc).total, 0);
        assert!(!doc.source().windows(6).any(|s| s == b"inside"));
        let retained = clean(
            &src,
            Choices {
                metadata: true,
                ..Default::default()
            },
            &[],
        )
        .unwrap();
        let r = inspect(&retained);
        assert!(r.found.actions && r.found.attachments && !r.found.metadata && !r.earlier);
        assert!(inspect(&src).earlier);
    }

    #[test]
    fn encrypted_copy_preserves_its_password_and_permissions() {
        let mut src = sample();
        let mut perms = pagebara_syntax::Permissions::ALL;
        perms.modify = false;
        src.set_password("reader", "owner", perms).unwrap();
        let locked = src.save_full().unwrap();
        let user = crate::session::reopen(locked.clone(), &["reader".into()]).unwrap();
        assert!(clean(&user, Choices::default(), &["reader".into()]).is_err());
        let owner = crate::session::reopen(locked, &["owner".into()]).unwrap();
        let protected = clean(&owner, Choices::default(), &["owner".into()]).unwrap();
        let bytes = protected.source().to_vec();
        assert!(crate::session::reopen(bytes.clone(), &[]).is_none());
        assert!(
            !crate::session::reopen(bytes, &["reader".into()])
                .unwrap()
                .permissions()
                .modify
        );
    }

    #[test]
    fn nested_metadata_and_associated_files_are_cleaned_selectively() {
        let src = Document::open(test_pdf::classic(&[
            "<</Type/Catalog/Pages 2 0 R>>",
            "<</Type/Pages/Kids[3 0 R]/Count 1>>",
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 10 10]/Resources<</Properties<</P[<</PieceInfo<</App(private-note)>>/AF[4 0 R]>>]>>>>>>",
            "<</Type/Filespec/F(note.txt)/EF<</F 5 0 R>>>>",
            "<</Type/EmbeddedFile/Length 4>>stream\nnote\nendstream",
            "<<>>",
        ],1)).unwrap();
        for (metadata, attachments) in [(true, false), (false, true), (true, true)] {
            let cleaned = clean(
                &src,
                Choices {
                    metadata,
                    attachments,
                    actions: false,
                },
                &[],
            )
            .unwrap();
            let report = inspect(&cleaned);
            assert_eq!(report.found.attachments, !attachments);
            assert_eq!(report.found.metadata, !metadata);
        }
    }

    #[test]
    fn verification_refuses_a_still_reachable_attachment() {
        let mut src = sample();
        let root = src.trailer().get(b"Root").unwrap().as_objref().unwrap();
        let mut catalog = src.catalog().unwrap().as_dict().unwrap().clone();
        catalog.set(
            b"Supplement",
            Object::Ref(pagebara_syntax::ObjRef::new(8, 0)),
        );
        src.set(root, catalog);
        let choices = Choices {
            attachments: true,
            ..Default::default()
        };
        assert!(clean(&src, choices, &[]).is_err());
    }

    #[test]
    fn resource_names_survive_cleaning_direct_and_indirect_dictionaries() {
        for resources in [
            "/Resources<</Font<</AA 6 0 R/Metadata 6 0 R/AF 6 0 R>>>>",
            "/Resources 4 0 R",
        ] {
            let page = format!("<</Type/Page/Parent 2 0 R/MediaBox[0 0 10 10] {resources}>>");
            let src = Document::open(test_pdf::classic(
                &[
                    "<</Type/Catalog/Pages 2 0 R>>",
                    "<</Type/Pages/Kids[3 0 R]/Count 1>>",
                    &page,
                    "<</Font 5 0 R>>",
                    "<</AA 6 0 R/Metadata 6 0 R/AF 6 0 R>>",
                    "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>",
                    "<<>>",
                ],
                1,
            ))
            .unwrap();
            // Remove the unused alternative layout from the direct fixture.
            let bytes = pagebara_pages::save_compact(&src).unwrap();
            let src = Document::open(bytes).unwrap();
            let report = inspect(&src);
            assert!(!report.found.actions && !report.found.attachments);
            let out = clean(
                &src,
                Choices {
                    actions: true,
                    attachments: true,
                    metadata: true,
                },
                &[],
            )
            .unwrap();
            assert_eq!(inspect(&out).total, 0);
            let page = out
                .get(pagebara_pages::PageTree::load(&out).pages()[0].r)
                .unwrap();
            let res = out.get_in(page.as_dict().unwrap(), b"Resources");
            let fonts = out.get_in(res.as_dict().unwrap(), b"Font");
            for key in [b"AA".as_slice(), b"Metadata", b"AF"] {
                let font = out.get_in(fonts.as_dict().unwrap(), key);
                assert_eq!(
                    font.as_dict().unwrap().name(b"BaseFont"),
                    Some(b"Helvetica".as_slice())
                );
            }
        }
    }

    #[test]
    fn ambiguous_resource_dictionary_roles_prevent_verified_export() {
        let doc = Document::open(test_pdf::classic(
            &[
                "<</Type/Catalog/Pages 2 0 R/Extra 4 0 R>>",
                "<</Type/Pages/Kids[3 0 R]/Count 1>>",
                "<</Type/Page/Parent 2 0 R/MediaBox[0 0 10 10]/Resources<</Font 4 0 R>>>>",
                "<<>>",
                "<<>>",
            ],
            1,
        ))
        .unwrap();
        assert!(inspect(&doc).incomplete.is_some());
        assert!(clean(&doc, Choices::default(), &[]).is_err());
    }

    #[test]
    fn selected_payloads_reachable_under_another_name_refuse_export() {
        for (alias, choices) in [
            (
                5,
                Choices {
                    attachments: true,
                    ..Choices::default()
                },
            ),
            (
                6,
                Choices {
                    metadata: true,
                    ..Choices::default()
                },
            ),
            (
                7,
                Choices {
                    metadata: true,
                    ..Choices::default()
                },
            ),
        ] {
            let catalog = format!("<</Type/Catalog/Pages 2 0 R/AF[4 0 R]/Extra {alias} 0 R>>");
            let src = Document::open(test_pdf::classic(
                &[
                    &catalog,
                    "<</Type/Pages/Kids[3 0 R]/Count 1>>",
                    "<</Type/Page/Parent 2 0 R/MediaBox[0 0 10 10]>>",
                    "<</Type/Filespec/EF<</F 5 0 R>>>>",
                    "<</Length 4>>stream\nnote\nendstream",
                    "(Private Author)",
                    "<</Author 6 0 R>>",
                ],
                1,
            ))
            .unwrap();
            assert!(inspect(&src).incomplete.is_none());
            assert!(clean(&src, choices, &[]).is_err());
            assert!(clean(&src, Choices::default(), &[]).is_ok());
        }
    }

    #[test]
    fn cleaning_keeps_internal_navigation_and_removes_external_actions_from_chains() {
        let mut src = sample();
        let id = pagebara_syntax::ObjRef::new(4, 0);
        let mut annotation = src.get(id).unwrap().as_dict().unwrap().clone();
        let mut navigation = Dict::new();
        navigation.set(b"S", Object::name(b"GoTo"));
        navigation.set(b"D", Object::string(b"chapter"));
        navigation.set(
            b"Next",
            vec![Object::Ref(pagebara_syntax::ObjRef::new(7, 0))],
        );
        annotation.set(b"A", navigation);
        src.set(id, annotation);
        let out = clean(
            &src,
            Choices {
                actions: true,
                ..Default::default()
            },
            &[],
        )
        .unwrap();
        let pages = pagebara_pages::PageTree::load(&out);
        let page = out.get(pages.pages()[0].r).unwrap();
        let annots = out.get_in(page.as_dict().unwrap(), b"Annots");
        let annot = out.resolve(&annots.as_array().unwrap()[0]);
        let a = out.get_in(annot.as_dict().unwrap(), b"A");
        let a = a.as_dict().unwrap();
        assert_eq!(a.name(b"S"), Some(b"GoTo".as_slice()));
        assert!(!a.contains(b"Next"));
    }

    #[test]
    fn an_action_entry_takes_precedence_over_an_incorrect_type() {
        let src = Document::open(test_pdf::classic(
            &[
                "<</Type/Catalog/Pages 2 0 R/Extra 6 0 R>>",
                "<</Type/Pages/Kids[3 0 R]/Count 1>>",
                "<</Type/Page/Parent 2 0 R/MediaBox[0 0 10 10]/Annots[4 0 R]>>",
                "<</Type/Annot/Subtype/Link/A<</S/GoTo/D(chapter)/Next[5 0 R]>>/PA 5 0 R>>",
                "<</Type/Other/S/URI/URI(https://links.example.org/)>>",
                "<</Type/StructElem/S/URI>>",
                "<<>>",
            ],
            1,
        ))
        .unwrap();
        let report = inspect(&src);
        assert!(report.incomplete.is_none() && report.found.actions);
        assert!(
            report
                .findings
                .iter()
                .any(|s| s.contains("links.example.org"))
        );
        let cleaned = clean(
            &src,
            Choices {
                actions: true,
                ..Default::default()
            },
            &[],
        )
        .unwrap();
        assert!(!inspect(&cleaned).found.actions);
        let cat = cleaned.catalog().unwrap();
        let extra = cleaned.get_in(cat.as_dict().unwrap(), b"Extra");
        assert_eq!(extra.as_dict().unwrap().name(b"S"), Some(b"URI".as_slice()));
    }

    #[test]
    fn a_dangling_reference_makes_inspection_partial() {
        let mut doc = sample();
        let id = doc.trailer().get(b"Root").unwrap().as_objref().unwrap();
        let mut catalog = doc.catalog().unwrap().as_dict().unwrap().clone();
        catalog.set(b"Extra", pagebara_syntax::ObjRef::new(90, 0));
        doc.set(id, catalog);
        assert!(inspect(&doc).incomplete.is_some());
        assert!(clean(&doc, Choices::default(), &[]).is_err());
    }

    #[test]
    fn repairs_and_incomplete_inspection_never_produce_a_verified_copy() {
        let doc = Document::open(b"%PDF-1.7\n1 0 obj\n<</Type/Catalog>>\nendobj\n%%EOF".to_vec())
            .unwrap();
        assert!(inspect(&doc).incomplete.is_some());
        assert!(clean(&doc, Choices::default(), &[]).is_err());
        let mut remaining = 1;
        assert!(!visit(
            &doc,
            &Object::Array(vec![Object::Null]),
            1,
            DictionaryRole::Object,
            0,
            &mut remaining,
            &mut Inspection::default()
        ));
    }
}
