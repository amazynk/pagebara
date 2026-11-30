use super::{Clips, Cover, Page, Scan, Shape, intersect};
use pagebara_content::{Interpreter, Matrix, Rect, oc::OptionalContent};
use pagebara_i18n::tr;
use pagebara_syntax::{Dict, Document, Object};

pub(super) fn inspect(scan: &mut Scan<'_>, page: &Page<'_>, appearances_left: &mut usize) {
    let doc = scan.doc;
    let annots = doc.get_in(page.dict, b"Annots");
    let Some(annots) = annots.as_array() else {
        return;
    };
    let oc = OptionalContent::new(doc);
    let mut interpreter = Interpreter::new(doc).with_content_limits(1 << 20, 20_000);
    for a in annots.iter().take(super::super::MAX_ANNOTS) {
        let obj = doc.resolve(a);
        let Some(d) = obj.as_dict() else { continue };
        if matches!(d.name(b"Subtype"), Some(b"Popup" | b"Redact"))
            || doc.get_in(d, b"F").as_int().unwrap_or(0) & (1 | 2 | 32) != 0
            || doc.get_in(d, b"CA").as_f64().unwrap_or(1.) != 1.
            || d.get(b"OC").is_some_and(|v| !oc.visible(doc, v))
        {
            continue;
        }
        let Some(rect) = Rect::from_object(&doc.get_in(d, b"Rect")) else {
            continue;
        };
        let Some(crop) = intersect(rect, page.crop) else {
            continue;
        };
        if *scan.left == 0 {
            break;
        }
        if let Some((object, placement)) = pagebara_render::normal_appearance(doc, d) {
            if *appearances_left == 0 {
                scan.report.skip(tr!(
                    "Some annotation appearances exceeded the review limit."
                ));
                break;
            }
            *appearances_left -= 1;
            let obj = doc.resolve(&object);
            if let Some(list) = obj
                .as_stream()
                .and_then(|s| interpreter.try_form(s, page.resources, placement))
            {
                scan.drawings(&list, crop, true);
            } else {
                scan.report.skip(tr!(
                    "Some annotation appearances exceeded the review limit."
                ));
            }
        } else if !d.contains(b"AP")
            && d.name(b"Subtype") == Some(b"Square")
            && let Some(shape) = square_interior(doc, d, rect)
        {
            scan.examine(
                usize::MAX,
                Cover::SolidRectangle,
                &shape,
                &Clips {
                    crop,
                    paths: vec![],
                },
            );
        }
    }
}

// A viewer may synthesize a Square's interior when no normal appearance was supplied.
// Stay inside the rectangle differences and the border, even with a wide stroke.
fn square_interior(doc: &Document, d: &Dict, rect: Rect) -> Option<Shape> {
    let color = doc.get_in(d, b"IC");
    let color = color.as_array()?;
    if !matches!(color.len(), 1 | 3 | 4)
        || !color.iter().all(|c| c.as_f64().is_some())
        || d.contains(b"BE")
    {
        return None;
    }
    let bs = doc.get_in(d, b"BS");
    let border = doc.get_in(d, b"Border");
    let width = bs
        .as_dict()
        .and_then(|b| doc.get_in(b, b"W").as_f64())
        .or_else(|| border.as_array()?.get(2)?.as_f64())
        .unwrap_or(1.)
        .max(0.) as f32;
    let mut inset = [width; 4];
    if let Some(rd) = d.get(b"RD") {
        let rd = doc.resolve(rd);
        let v: &[Object; 4] = rd.as_array()?.try_into().ok()?;
        for (i, n) in v.iter().enumerate() {
            inset[i] += n.as_f64()?.max(0.) as f32;
        }
    }
    let x = rect.x0 + inset[0];
    let y = rect.y0 + inset[1];
    let w = rect.x1 - inset[2] - x;
    let h = rect.y1 - inset[3] - y;
    if w <= 0. || h <= 0. {
        return None;
    }
    Shape::unit(Matrix::new(w, 0., 0., h, x, y))
}
