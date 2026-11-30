use super::{Review, display_name};
mod covers;

use pagebara_content::display::NONE;
use pagebara_content::{Rect, extract_text, oc::OptionalContent};
use pagebara_i18n::tr;
use pagebara_pages::PageTree;
use pagebara_render::{PixelRect, RenderRequest, Renderer, background};
use pagebara_syntax::{Dict, Document, ObjRef, Object};
use std::collections::HashSet;

const MAX_PAGES: usize = 128;
const MAX_ANNOTS: usize = 2048;
const MAX_GLYPHS: usize = 32_768;
const QR_SIDE: u32 = 1024;
const QR_PIXELS: usize = 32 << 20;

pub(super) struct Budget {
    pages: usize,
    pixels: usize,
    appearances: usize,
    comparisons: usize,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            pages: MAX_PAGES,
            pixels: QR_PIXELS,
            appearances: 128,
            comparisons: 4_000_000,
        }
    }
}

pub(super) fn inspect(
    doc: &Document,
    report: &mut Review,
    budget: &mut Budget,
    stop: &impl Fn() -> bool,
) {
    let tree = PageTree::open(doc);
    let count = tree.len().min(budget.pages);
    budget.pages -= count;
    let oc = OptionalContent::new(doc);
    let mut fields = HashSet::new();
    let mut decoder = quircs::Quirc::default();
    let renderer = Renderer::for_background(doc.clone());
    let mut interpreter = background::interpreter(doc);
    let readable = doc.is_owner() || doc.permissions().copy;
    if !readable {
        report.skip(tr!(
            "Document permissions restrict page-text and QR inspection."
        ));
    }
    for i in 0..count {
        if stop() {
            return;
        }
        let Some(info) = tree.page(i) else {
            report.skip(tr!("Some pages could not be read."));
            continue;
        };
        let Some(obj) = doc.get(info.r) else {
            report.skip(tr!("Some pages could not be read."));
            continue;
        };
        let Some(page) = obj.as_dict() else {
            report.skip(tr!("Some pages could not be read."));
            continue;
        };
        let res = background::page_resources(doc, page);
        for key in [b"Properties".as_slice(), b"XObject"] {
            let group = doc.get_in(&res, key);
            if let Some(d) = group.as_dict() {
                if d.len() > MAX_ANNOTS {
                    report.skip(tr!("Some page resources exceeded the review limit."));
                }
                if d.iter().take(MAX_ANNOTS).any(|(_, v)| {
                    if key == b"Properties" {
                        return !oc.visible(doc, v);
                    }
                    doc.resolve(v)
                        .as_dict()
                        .and_then(|d| d.get(b"OC"))
                        .is_some_and(|v| !oc.visible(doc, v))
                }) {
                    report.add(
                        Some(i),
                        "hidden_layer",
                        tr!("Page resources reference a layer hidden by default."),
                    );
                    break;
                }
            }
        }
        let list = readable.then(|| interpreter.try_page(page, &res)).flatten();
        let content = list.as_ref().filter(|l| l.glyphs.len() <= MAX_GLYPHS);
        if readable && content.is_none() {
            report.skip(tr!(
                "Some page content could not be inspected within the drawing limits."
            ));
        }
        let text = content.map(|list| extract_text(doc, list));
        let mut visible = vec![];
        if let (Some(list), Some(text)) = (content, &text) {
            let b = info.crop_box;
            let crop = Rect::new(b.x0 as f32, b.y0 as f32, b.x1 as f32, b.y1 as f32);
            visible = covers::inspect(
                doc,
                covers::Page {
                    number: i,
                    crop,
                    dict: page,
                    resources: &res,
                },
                list,
                text,
                &mut budget.comparisons,
                &mut budget.appearances,
                report,
            );
        }
        let annots = doc.get_in(page, b"Annots");
        let annots = annots.as_array().unwrap_or_default();
        if annots.len() > MAX_ANNOTS {
            report.skip(tr!("Some page annotations exceeded the review limit."));
        }
        for a in annots.iter().take(MAX_ANNOTS) {
            let obj = doc.resolve(a);
            let Some(d) = obj.as_dict() else { continue };
            let subtype = d.name(b"Subtype");
            let rect = Rect::from_object(&doc.get_in(d, b"Rect"));
            let bounds = rect.map(pdf_bounds);
            if subtype == Some(b"Widget") {
                if let Some((id, label)) = filled_field(doc, d, a.as_objref()) {
                    if let Some(id) = id {
                        fields.insert(id);
                    }
                    report.located(Some(i), "form_field", label, bounds);
                }
            } else if matches!(subtype, Some(b"Text" | b"FreeText" | b"Popup"))
                || (d.contains(b"Contents") && !matches!(subtype, Some(b"Link" | b"Redact")))
            {
                report.located(
                    Some(i),
                    "comment",
                    tr!("Comment or annotation text"),
                    bounds,
                );
            }
            if d.get(b"OC").is_some_and(|v| !oc.visible(doc, v)) {
                report.located(
                    Some(i),
                    "hidden_layer",
                    tr!("Annotation on a layer hidden by default"),
                    bounds,
                );
            }
            if subtype == Some(b"Redact") {
                report.unapplied_mark_page.get_or_insert(i);
                report.located(
                    Some(i),
                    "redaction",
                    tr!("Unapplied redaction mark"),
                    bounds,
                );
            }
            let (Some(rect), Some(text)) = (rect, &text) else {
                continue;
            };
            if !matches!(subtype, Some(b"Link" | b"Redact" | b"Widget")) {
                continue;
            }
            if !charge(&mut budget.comparisons, text.chars.len(), report) {
                continue;
            }
            if subtype == Some(b"Redact")
                && text
                    .chars
                    .iter()
                    .any(|c| c.glyph != NONE && inside(c.bbox(), rect))
            {
                report.located(
                    Some(i),
                    "redaction",
                    tr!("Extractable text remains under a redaction mark."),
                    bounds,
                );
            }
            let action = doc.get_in(d, b"A");
            if let Some(a) = action.as_dict().filter(|a| a.name(b"S") == Some(b"URI"))
                && let Some(target) = doc
                    .get_in(a, b"URI")
                    .as_string()
                    .and_then(|v| std::str::from_utf8(v).ok())
                    .and_then(crate::web_link::parse)
            {
                if subtype == Some(b"Widget") {
                    report.located(
                        Some(i),
                        "form_action",
                        tr!(
                            "Activating this form button opens {}.",
                            target.host_str().unwrap_or_default()
                        ),
                        bounds,
                    );
                }
                let mut label = String::new();
                for c in &text.chars {
                    if inside(c.bbox(), rect)
                        && (c.glyph == NONE || visible.get(c.glyph as usize) == Some(&true))
                    {
                        if label.len() > 2048 {
                            break;
                        }
                        label.push_str(text.char_text(c));
                    }
                }
                if let Some(host) = displayed_host(&label)
                    && let Some(dest) = target.host_str()
                    && host != dest
                {
                    report.located(
                        Some(i),
                        "link_label",
                        tr!(
                            "Link text shows {} but the destination host is {}.",
                            host,
                            dest
                        ),
                        bounds,
                    );
                }
            }
        }
        if readable && list.is_some() {
            qr_page(
                i,
                crate::pages::PageGeom::of(&info),
                &renderer,
                &mut decoder,
                &mut budget.pixels,
                report,
            );
        }
    }
    if tree.len() > count {
        report.skip(tr!("Only the first {} pages were reviewed.", count));
    }
    unplaced_fields(doc, &fields, report);
    let cat = doc.catalog();
    if let Some(cat) = cat.as_deref().and_then(Object::as_dict) {
        let props = doc.get_in(cat, b"OCProperties");
        if let Some(props) = props.as_dict() {
            let groups = doc.get_in(props, b"OCGs");
            let groups = groups.as_array().unwrap_or_default();
            if groups.len() > MAX_ANNOTS {
                report.skip(tr!("Some document layers exceeded the review limit."));
            }
            for g in groups
                .iter()
                .take(MAX_ANNOTS)
                .filter(|g| !oc.visible(doc, g))
            {
                let group = doc.resolve(g);
                let name = group
                    .as_dict()
                    .and_then(|d| d.get(b"Name"))
                    .and_then(Object::as_string)
                    .filter(|b| b.len() <= 512)
                    .map(|b| display_name(&crate::text::decode(b)))
                    .unwrap_or_default();
                report.add(
                    None,
                    "hidden_layer",
                    tr!("Layer hidden by default · {}", name),
                );
            }
        }
    }
}

fn value_present(doc: &Document, o: &Object) -> bool {
    match &*doc.resolve(o) {
        Object::Null => false,
        Object::String(s) => !s.bytes.is_empty(),
        Object::Name(n) => n.as_bytes() != b"Off" && !n.as_bytes().is_empty(),
        Object::Array(a) => !a.is_empty(),
        _ => true,
    }
}

// A widget can inherit its value and field type from its parents.
fn filled_field(doc: &Document, d: &Dict, id: Option<ObjRef>) -> Option<(Option<ObjRef>, String)> {
    let mut node = d;
    let mut parent;
    let mut id = id;
    let mut field_type = None;
    let mut value = None;
    for _ in 0..64 {
        field_type = field_type.or_else(|| node.name(b"FT").map(|n| n.to_vec()));
        if value.is_none()
            && let Some(v) = node.get(b"V")
        {
            value = Some((id, value_present(doc, v)));
        }
        let Some(r) = node.get(b"Parent").and_then(Object::as_objref) else {
            break;
        };
        parent = doc.get(r)?;
        node = parent.as_dict()?;
        id = Some(r);
    }
    if field_type.as_deref() == Some(b"Sig") {
        return None;
    }
    let (id, true) = value? else { return None };
    Some((id, tr!("Form field contains a value")))
}

fn unplaced_fields(doc: &Document, placed: &HashSet<ObjRef>, report: &mut Review) {
    let Some(cat) = doc.catalog() else { return };
    let Some(cat) = cat.as_dict() else { return };
    let af = doc.get_in(cat, b"AcroForm");
    let Some(af) = af.as_dict() else { return };
    if af.contains(b"XFA") {
        report.skip(tr!("XFA form data was not inspected."));
    }
    let roots = doc.get_in(af, b"Fields");
    let mut todo = Vec::new();
    let mut seen = HashSet::new();
    let mut left = 8192usize;
    let mut push = |arr: &[Object], todo: &mut Vec<ObjRef>| {
        let n = arr.len().min(left);
        left -= n;
        todo.extend(arr[..n].iter().filter_map(Object::as_objref));
        n == arr.len() && arr[..n].iter().all(|o| o.as_objref().is_some())
    };
    let mut complete = push(roots.as_array().unwrap_or_default(), &mut todo);
    while let Some(id) = todo.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(o) = doc.get(id) else { continue };
        let Some(d) = o.as_dict() else { continue };
        if d.contains(b"V") && !placed.contains(&id) && filled_field(doc, d, Some(id)).is_some() {
            report.add(
                None,
                "form_field",
                tr!(
                    "Object {} · Form field contains a value; page not located.",
                    id.num
                ),
            );
        }
        let kids = doc.get_in(d, b"Kids");
        complete &= push(kids.as_array().unwrap_or_default(), &mut todo);
    }
    if !complete {
        report.skip(tr!(
            "Some form fields could not be inspected within the field limit."
        ));
    }
}

fn pdf_bounds(rect: Rect) -> [f64; 4] {
    [rect.x0, rect.y0, rect.x1, rect.y1].map(f64::from)
}

fn inside(a: Rect, b: Rect) -> bool {
    a.x0 >= b.x0 - 0.5 && a.x1 <= b.x1 + 0.5 && a.y0 >= b.y0 - 0.5 && a.y1 <= b.y1 + 0.5
}

fn charge(left: &mut usize, n: usize, r: &mut Review) -> bool {
    if let Some(remaining) = left.checked_sub(n) {
        *left = remaining;
        return true;
    }
    r.skip(tr!(
        "Some text overlaps and link labels exceeded the comparison limit."
    ));
    false
}

fn displayed_host(label: &str) -> Option<String> {
    for word in label.split_whitespace() {
        let word = word
            .trim_matches(['(', ')', '[', ']', '<', '>', ',', ';', '\"'])
            .trim_end_matches('.');
        let url = if word.contains("://") {
            crate::web_link::parse(word)
        } else if word.contains('.') && !word.contains('@') && !looks_like_filename(word) {
            crate::web_link::parse(&format!("https://{word}"))
        } else {
            None
        };
        if let Some(u) = url
            && let Some(host) = u.host_str()
            && host.contains('.')
        {
            return Some(host.to_owned());
        }
    }
    None
}

// Plain filenames are common link captions. A printed URL or domain followed by a path
// is still a destination even when the path ends in one of these extensions.
fn looks_like_filename(word: &str) -> bool {
    !word.contains('/')
        && word.rsplit_once('.').is_some_and(|(_, ext)| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "pdf"
                    | "doc"
                    | "docx"
                    | "xls"
                    | "xlsx"
                    | "ppt"
                    | "pptx"
                    | "txt"
                    | "png"
                    | "jpg"
                    | "jpeg"
                    | "zip"
            )
        })
}

fn qr_page(
    i: usize,
    geom: crate::pages::PageGeom,
    renderer: &Renderer,
    decoder: &mut quircs::Quirc,
    pixels: &mut usize,
    report: &mut Review,
) {
    let Some((w, h)) = renderer.page_size(i) else {
        report.skip(tr!("Some pages could not be rendered for QR inspection."));
        return;
    };
    if !(w.is_finite() && h.is_finite() && w > 0. && h > 0.) {
        report.skip(tr!("Some pages could not be rendered for QR inspection."));
        return;
    }
    let scale = QR_SIDE as f32 / w.max(h);
    if !scale.is_finite() {
        report.skip(tr!("Some pages could not be rendered for QR inspection."));
        return;
    }
    let pw = (w * scale).ceil().clamp(1., QR_SIDE as f32) as u32;
    let ph = (h * scale).ceil().clamp(1., QR_SIDE as f32) as u32;
    let Some(rest) = pixels.checked_sub((pw * ph) as usize) else {
        report.skip(tr!("Some pages exceeded the QR image budget."));
        return;
    };
    *pixels = rest;
    let req = RenderRequest::new(
        scale,
        PixelRect {
            x: 0,
            y: 0,
            w: pw,
            h: ph,
        },
    );
    let Ok(img) = renderer.render(i, &req) else {
        report.skip(tr!("Some pages could not be rendered for QR inspection."));
        return;
    };
    let gray: Vec<_> = img
        .data
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| ((77 * u32::from(p[0]) + 150 * u32::from(p[1]) + 29 * u32::from(p[2])) >> 8) as u8)
        .collect();
    for code in decoder.identify(pw as usize, ph as usize, &gray) {
        let Some((code, data)) = code
            .ok()
            .and_then(|c| c.decode().ok().map(|data| (c, data)))
        else {
            report.skip(tr!("A QR candidate could not be decoded."));
            continue;
        };
        let url = std::str::from_utf8(&data.payload)
            .ok()
            .and_then(crate::web_link::parse);
        let message = match url.and_then(|u| u.host_str().map(str::to_owned)) {
            Some(host) => tr!("QR code links to {}", host),
            None => tr!("QR code contains non-web data or a blocked address."),
        };
        let corners = code.corners.map(|p| {
            (
                f64::from(p.x) / f64::from(scale),
                f64::from(p.y) / f64::from(scale),
            )
        });
        let mut xs = corners.map(|(x, _)| x);
        let mut ys = corners.map(|(_, y)| y);
        xs.sort_by(f64::total_cmp);
        ys.sort_by(f64::total_cmp);
        let bounds = geom.rect_to_pdf([xs[0], ys[0], xs[3] - xs[0], ys[3] - ys[0]]);
        report.located(Some(i), "qr_code", message, Some(bounds));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn link_labels_separate_web_addresses_from_filenames_and_email() {
        assert_eq!(displayed_host("Get invoice.pdf"), None);
        assert_eq!(displayed_host("Send to help@example.org"), None);
        assert_eq!(
            displayed_host("Visit WWW.Example.org/report.pdf").as_deref(),
            Some("www.example.org")
        );
        assert_eq!(
            displayed_host("https://Example.org/report.pdf").as_deref(),
            Some("example.org")
        );
    }
}
