//! Compare extractable page glyphs with later opaque paint, including annotation appearances.
mod annotations;
mod shape;

use super::super::{Cover, Review};
use super::{charge, pdf_bounds};
use pagebara_content::display::{
    BlendMode, Cmd, ColorSpace, ColorSpaceKind, Image, ImageSource, NONE, Paint, TextMode,
};
use pagebara_content::{DisplayList, Point, Rect, TextPage};
use pagebara_i18n::tr;
use pagebara_render::{DefaultGlyphs, GlyphOutlines, GlyphSource};
use pagebara_syntax::{Dict, Document};
use shape::{Shape, encloses, intersect};
use std::{collections::HashMap, sync::Arc};

fn normal_opaque(p: &Paint) -> bool {
    p.alpha == 1.0 && p.soft_mask == NONE && p.blend == BlendMode::Normal && !p.overprint
}

fn marking(doc: &Document, list: &DisplayList, space: ColorSpace) -> bool {
    let ColorSpace::Other(i) = space else {
        return true;
    };
    let s = &list.color_spaces[i as usize];
    match s.kind {
        ColorSpaceKind::CalGray
        | ColorSpaceKind::CalRgb
        | ColorSpaceKind::Lab
        | ColorSpaceKind::IccBased => true,
        ColorSpaceKind::Indexed => s.base.is_some_and(|base| marking(doc, list, base)),
        ColorSpaceKind::Separation | ColorSpaceKind::DeviceN => {
            let obj = doc.resolve(&s.object);
            let Some(names) = obj.as_array().and_then(|a| a.get(1)) else {
                return false;
            };
            let names = doc.resolve(names);
            if s.kind == ColorSpaceKind::Separation {
                return names.as_name().is_some_and(|n| n != b"None");
            }
            names.as_array().is_some_and(|a| {
                a.iter()
                    .take(32)
                    .any(|o| doc.resolve(o).as_name().is_some_and(|n| n != b"None"))
            })
        }
        ColorSpaceKind::Unknown | ColorSpaceKind::Pattern => false,
    }
}

fn fill_color(doc: &Document, list: &DisplayList, p: &Paint) -> Option<Cover> {
    if !normal_opaque(p) || p.pattern != NONE || !marking(doc, list, p.space) {
        return None;
    }
    let c = list.paint_components(p);
    let dark = match p.space {
        ColorSpace::DeviceGray | ColorSpace::DeviceRgb => c.iter().all(|v| *v <= 0.12),
        ColorSpace::DeviceCmyk => c.get(3).is_some_and(|k| *k >= 0.88),
        ColorSpace::Other(_) => false,
    };
    Some(if dark {
        Cover::DarkRectangle
    } else {
        Cover::SolidRectangle
    })
}

fn unmasked_image(doc: &Document, image: &Image) -> bool {
    if image.is_mask || image.width == 0 || image.height == 0 {
        return false;
    }
    let unmasked = |d: &Dict| {
        !d.contains(b"Mask")
            && !d.contains(b"SMask")
            && d.get(b"SMaskInData")
                .is_none_or(|v| doc.resolve(v).as_int() == Some(0))
    };
    match &image.source {
        ImageSource::Inline(s) => !doc.raw(s).is_empty() && unmasked(&s.dict),
        ImageSource::XObject(o) => doc
            .resolve(o)
            .as_stream()
            .is_some_and(|s| !doc.raw(s).is_empty() && unmasked(&s.dict)),
    }
}

const MAX_CLIPS: usize = 32;

struct Clips {
    crop: Rect,
    paths: Vec<Option<Shape>>,
}

impl Clips {
    fn bounds(&self, mut b: Rect) -> Option<Rect> {
        b = intersect(b, self.crop)?;
        for path in &self.paths {
            b = intersect(b, path.as_ref()?.bounds)?;
        }
        Some(b)
    }

    fn contains(&self, quad: &[Point; 4]) -> bool {
        encloses(self.crop, Rect::from_points(quad))
            && self
                .paths
                .iter()
                .all(|p| p.as_ref().is_some_and(|s| s.covering(quad).is_some()))
    }

    fn cost(&self) -> usize {
        self.paths.iter().flatten().map(Shape::cost).sum()
    }
}

fn walk(list: &DisplayList, crop: Rect, mut visit: impl FnMut(usize, Cmd, &Clips, bool)) {
    let mut clips = Clips {
        crop,
        paths: vec![],
    };
    let mut groups = Vec::new();
    for (index, &cmd) in list.cmds.iter().enumerate() {
        let normal = groups.last().copied().unwrap_or(true);
        match cmd {
            Cmd::Clip { path, ctm, rule } => {
                let shape = (clips.paths.len() < MAX_CLIPS)
                    .then(|| Shape::path(list.path(path), list.matrix(ctm), rule))
                    .flatten();
                clips.paths.push(shape);
            }
            Cmd::ClipText { .. } => clips.paths.push(None),
            Cmd::PopClip { count } => clips
                .paths
                .truncate(clips.paths.len().saturating_sub(count as usize)),
            Cmd::BeginGroup { group } => {
                let g = &list.groups[group as usize];
                groups.push(normal && !g.knockout && normal_opaque(list.paint(g.paint)));
            }
            Cmd::EndGroup => {
                groups.pop();
            }
            _ => visit(index, cmd, &clips, normal),
        }
    }
}

#[derive(Clone, Default)]
struct Glyph {
    quad: Option<[Point; 4]>,
    shown: Option<usize>,
    ocr: bool,
    scan: Option<Rect>,
}

#[derive(Default)]
struct Ink {
    bounds: HashMap<(u32, u32), Option<Rect>>,
    font: Option<(u32, Option<Arc<dyn GlyphOutlines>>)>,
    limited: bool,
}

impl Ink {
    fn bounds(&mut self, doc: &Document, list: &DisplayList, font: u32, code: u32) -> Option<Rect> {
        if let Some(r) = self.bounds.get(&(font, code)) {
            return *r;
        }
        if self.bounds.len() >= 4096 {
            self.limited = true;
            return None;
        }
        let f = &list.fonts[font as usize].font;
        if self.font.as_ref().is_none_or(|(id, _)| *id != font) {
            self.font = Some((font, DefaultGlyphs.load(doc, f)));
        }
        let bounds = self
            .font
            .as_ref()
            .and_then(|(_, source)| source.as_ref())
            .and_then(|s| s.outline(doc, f, code))
            .and_then(|o| o.bounds())
            .filter(|b| b.width() > 0. && b.height() > 0.);
        self.bounds.insert((font, code), bounds);
        bounds
    }
}

struct Scan<'a> {
    doc: &'a Document,
    page: usize,
    glyphs: Vec<Glyph>,
    first_visible: usize,
    has_ocr: bool,
    reported: Vec<(Cover, Rect)>,
    left: &'a mut usize,
    report: &'a mut Review,
}

impl Scan<'_> {
    fn examine(&mut self, index: usize, cover: Cover, shape: &Shape, clips: &Clips) {
        if clips.paths.len() > MAX_CLIPS {
            self.report
                .skip(tr!("Some drawing clips exceeded the overlay review limit."));
            return;
        }
        let Some(area) = clips.bounds(shape.bounds) else {
            return;
        };
        if area.width() < 2. || area.height() < 2. {
            return;
        }
        let cost = self
            .glyphs
            .len()
            .saturating_mul(shape.cost() + clips.cost());
        if !charge(self.left, cost, self.report) {
            return;
        }
        for g in &mut self.glyphs {
            let (Some(shown), Some(quad)) = (g.shown, g.quad) else {
                continue;
            };
            // OCR can precede or follow its scan. The scan becomes the reference for later paint.
            if !g.ocr && shown >= index {
                continue;
            }
            if g.ocr && cover != Cover::Image && g.scan.is_none() {
                continue;
            }
            if !encloses(area, Rect::from_points(&quad)) || !clips.contains(&quad) {
                continue;
            }
            let Some(location) = shape.covering(&quad).and_then(|r| intersect(r, area)) else {
                continue;
            };
            if g.ocr {
                let localized = g.scan.is_some_and(|scan| {
                    !encloses(location, scan) && (cover != Cover::Image || encloses(scan, location))
                });
                if !localized {
                    if cover == Cover::Image {
                        g.scan = Some(location);
                    }
                    continue;
                }
            }
            if self.reported.contains(&(cover, location)) {
                continue;
            }
            if self.reported.len() == 32 {
                self.report
                    .skip(tr!("Some overlays exceeded the per-page review limit."));
                break;
            }
            self.reported.push((cover, location));
            self.report.covered(self.page, cover, pdf_bounds(location));
        }
    }

    fn drawings(&mut self, list: &DisplayList, crop: Rect, annotation: bool) {
        walk(list, crop, |index, cmd, clips, normal| {
            if !normal || (!annotation && index <= self.first_visible && !self.has_ocr) {
                return;
            }
            let (cover, shape) = match cmd {
                Cmd::Fill {
                    path,
                    ctm,
                    paint,
                    rule,
                } => {
                    let Some(cover) = fill_color(self.doc, list, list.paint(paint)) else {
                        return;
                    };
                    let path = list.path(path);
                    if shape::too_many_parts(path) {
                        self.report
                            .skip(tr!("Some complex fills exceeded the overlay review limit."));
                        return;
                    }
                    (cover, Shape::path(path, list.matrix(ctm), rule))
                }
                Cmd::Image { image, ctm, paint }
                    if normal_opaque(list.paint(paint))
                        && unmasked_image(self.doc, &list.images[image as usize]) =>
                {
                    (Cover::Image, Shape::unit(list.matrix(ctm)))
                }
                _ => return,
            };
            if let Some(shape) = shape {
                self.examine(
                    if annotation { usize::MAX } else { index },
                    cover,
                    &shape,
                    clips,
                );
            }
        });
    }
}

pub(super) struct Page<'a> {
    pub number: usize,
    pub crop: Rect,
    pub dict: &'a Dict,
    pub resources: &'a Dict,
}

pub(super) fn inspect(
    doc: &Document,
    page: Page<'_>,
    list: &DisplayList,
    text: &TextPage,
    left: &mut usize,
    appearances_left: &mut usize,
    report: &mut Review,
) -> Vec<bool> {
    let mut visible = vec![false; list.glyphs.len()];
    let mut glyphs = vec![Glyph::default(); list.glyphs.len()];
    for c in &text.chars {
        if let Some(g) = glyphs.get_mut(c.glyph as usize)
            && !text.char_text(c).trim().is_empty()
        {
            g.quad = Some(c.quad);
        }
    }
    let has_drawings = page.dict.contains(b"Annots")
        || list
            .cmds
            .iter()
            .any(|cmd| matches!(cmd, Cmd::Fill { .. } | Cmd::Image { .. }));
    let mut first_visible = usize::MAX;
    let mut has_ocr = false;
    let mut ink = Ink::default();
    let mut invisible = false;
    walk(list, page.crop, |index, cmd, clips, normal| {
        let Cmd::Text { run } = cmd else { return };
        let r = &list.runs[run as usize];
        let paints = (r.mode.fills() && list.paint(r.fill).alpha > 0.)
            || (r.mode.strokes() && list.paint(r.stroke).alpha > 0.);
        invisible |= !paints && r.glyphs.0 < r.glyphs.1;
        let ids = r.glyphs.0 as usize..r.glyphs.1 as usize;
        visible[ids.clone()].fill(paints);
        let ocr = r.mode == TextMode::Invisible;
        if !has_drawings || !normal || !(paints || ocr) {
            return;
        }
        if clips.paths.len() > MAX_CLIPS {
            report.skip(tr!("Some drawing clips exceeded the overlay review limit."));
            return;
        }
        if !charge(left, ids.len() * (1 + clips.cost()), report) {
            return;
        }
        for id in ids {
            let g = &mut glyphs[id];
            let Some(mut quad) = g.quad else { continue };
            let glyph = &list.glyphs[id];
            if !r.mode.strokes()
                && let Some(b) = ink.bounds(doc, list, r.font, glyph.code)
            {
                let m = r.glyph_matrix(glyph);
                quad = b.corners().map(|p| m.apply(p));
            }
            let b = Rect::from_points(&quad);
            if b.width() > 0. && b.height() > 0. && clips.contains(&quad) {
                g.quad = Some(quad);
                g.shown = Some(index);
                g.ocr = ocr;
                if ocr {
                    has_ocr = true;
                } else {
                    first_visible = first_visible.min(index);
                }
            }
        }
    });
    if ink.limited {
        report.skip(tr!("Some letters exceeded the glyph outline review limit."));
    }
    if has_ocr || first_visible != usize::MAX {
        let mut scan = Scan {
            doc,
            page: page.number,
            glyphs,
            first_visible,
            has_ocr,
            reported: Vec::new(),
            left,
            report,
        };
        scan.drawings(list, page.crop, false);
        annotations::inspect(&mut scan, &page, appearances_left);
    }
    if invisible && !text.text.trim().is_empty() {
        let word = text.words.iter().find(|w| {
            text.chars[w.chars.0 as usize..w.chars.1 as usize]
                .iter()
                .any(|c| visible.get(c.glyph as usize) == Some(&false))
        });
        report.located(
            Some(page.number),
            "invisible_text",
            tr!("Invisible text is present; it may be an OCR layer."),
            word.map(|w| pdf_bounds(w.bbox)),
        );
    }
    visible
}
