//! Rectangular fills in drawing coordinates. Winding is evaluated before applying the CTM.
use pagebara_content::display::{FillRule, Path, Verb};
use pagebara_content::{Matrix, Point, Rect};

pub(super) const MAX_PARTS: usize = 32;

pub(super) fn too_many_parts(path: Path<'_>) -> bool {
    let prefix = &path.verbs[..path.verbs.len().min(MAX_PARTS * 6)];
    !prefix.contains(&Verb::Cubic)
        && (path.verbs.len() > MAX_PARTS * 6
            || prefix.iter().filter(|&&v| v == Verb::Move).count() > MAX_PARTS)
}

pub(super) fn intersect(a: Rect, b: Rect) -> Option<Rect> {
    let r = Rect {
        x0: a.x0.max(b.x0),
        y0: a.y0.max(b.y0),
        x1: a.x1.min(b.x1),
        y1: a.y1.min(b.y1),
    };
    (r.width() > 0. && r.height() > 0.).then_some(r)
}

pub(super) fn encloses(a: Rect, b: Rect) -> bool {
    a.x0 <= b.x0 && a.y0 <= b.y0 && a.x1 >= b.x1 && a.y1 >= b.y1
}

const UNIT: Rect = Rect {
    x0: 0.,
    y0: 0.,
    x1: 1.,
    y1: 1.,
};

struct Rectangle {
    bounds: Rect,
    inverse: Matrix,
    sign: i32,
}

impl Rectangle {
    fn new(m: Matrix) -> Option<Self> {
        Some(Self {
            bounds: UNIT.transform(&m),
            inverse: m.invert().filter(Matrix::is_finite)?,
            sign: if m.determinant() > 0. { 1 } else { -1 },
        })
    }

    fn local_bounds(&self, quad: &[Point; 4]) -> Rect {
        Rect::from_points(&quad.map(|p| self.inverse.apply(p)))
    }
}

fn rectangle(verbs: &[Verb], points: &[Point]) -> Option<Matrix> {
    let verbs = verbs.strip_suffix(&[Verb::Close]).unwrap_or(verbs);
    let points = match (verbs, points) {
        ([Verb::Move, Verb::Line, Verb::Line, Verb::Line], p) => p,
        ([Verb::Move, Verb::Line, Verb::Line, Verb::Line, Verb::Line], [p @ .., last])
            if p.first() == Some(last) =>
        {
            p
        }
        _ => return None,
    };
    let &[a, b, c, d]: &[Point; 4] = points.try_into().ok()?;
    let (ux, uy) = (b.x - a.x, b.y - a.y);
    let (vx, vy) = (d.x - a.x, d.y - a.y);
    let product = ux.hypot(uy) * vx.hypot(vy);
    if !product.is_finite()
        || product == 0.
        || (ux * vx + uy * vy).abs() > product * 1e-5
        || (c.x - b.x - vx).abs() > 0.001
        || (c.y - b.y - vy).abs() > 0.001
    {
        return None;
    }
    Some(Matrix::new(ux, uy, vx, vy, a.x, a.y))
}

pub(super) struct Shape {
    pub bounds: Rect,
    rectangles: Vec<Rectangle>,
    rule: FillRule,
    // Parallel, axis-aligned subpaths have exact filled intervals between successive x edges.
    bands: Vec<Band>,
    to_path: Matrix,
}

struct Band {
    left: f32,
    right: f32,
    spans: Vec<(f32, f32)>,
}

impl Shape {
    pub fn unit(m: Matrix) -> Option<Self> {
        let rect = Rectangle::new(m)?;
        Some(Self {
            bounds: rect.bounds,
            rectangles: vec![rect],
            rule: FillRule::NonZero,
            bands: vec![],
            to_path: Matrix::IDENTITY,
        })
    }

    pub fn path(path: Path<'_>, ctm: Matrix, rule: FillRule) -> Option<Self> {
        if path.verbs.len() > MAX_PARTS * 6 {
            return None;
        }
        let mut matrices = Vec::new();
        let mut points = path.points;
        for verbs in path.verbs.chunk_by(|_, next| *next != Verb::Move) {
            let count = verbs.iter().map(|v| v.points()).sum();
            let (subpath, rest) = points.split_at_checked(count)?;
            matrices.push(rectangle(verbs, subpath)?);
            if matrices.len() > MAX_PARTS {
                return None;
            }
            points = rest;
        }
        if matrices.len() == 1 {
            return Self::unit(matrices[0].then(&ctm));
        }
        let rects: Vec<_> = matrices
            .iter()
            .map(|m| Rectangle::new(m.then(&ctm)))
            .collect::<Option<_>>()?;
        let bounds = rects.iter().map(|r| r.bounds).reduce(|a, b| a.union(&b))?;
        let bands = if matrices
            .iter()
            .all(|m| (m.b == 0. && m.c == 0.) || (m.a == 0. && m.d == 0.))
        {
            bands(&matrices, rule)
        } else {
            vec![]
        };
        Some(Self {
            bounds,
            rectangles: rects,
            rule,
            bands,
            to_path: ctm.invert().filter(Matrix::is_finite)?,
        })
    }

    pub fn cost(&self) -> usize {
        self.rectangles.len() + self.bands.len()
    }

    /// A painted location containing the entire glyph. A hole can lie wholly inside the glyph.
    pub fn covering(&self, quad: &[Point; 4]) -> Option<Rect> {
        let mut winding = 0i32;
        let mut partial = false;
        let mut hit = None;
        for r in &self.rectangles {
            let b = r.local_bounds(quad);
            if encloses(UNIT, b) {
                winding += r.sign;
                hit = Some(r.bounds);
            } else if intersect(UNIT, b).is_some() {
                partial = true;
            }
        }
        if !partial {
            return hit.filter(|_| filled(winding, self.rule));
        }
        if self.bands.is_empty() {
            return None;
        }
        let b = Rect::from_points(&quad.map(|p| self.to_path.apply(p)));
        if b.x0 < self.bands.first()?.left || b.x1 > self.bands.last()?.right {
            return None;
        }
        let covered = self
            .bands
            .iter()
            .filter(|s| s.left < b.x1 && s.right > b.x0)
            .all(|s| s.spans.iter().any(|&(lo, hi)| lo <= b.y0 && hi >= b.y1));
        covered.then(|| Rect::from_points(quad))
    }
}

fn filled(winding: i32, rule: FillRule) -> bool {
    match rule {
        FillRule::NonZero => winding != 0,
        FillRule::EvenOdd => winding % 2 != 0,
    }
}

fn bands(matrices: &[Matrix], rule: FillRule) -> Vec<Band> {
    let rects: Vec<_> = matrices
        .iter()
        .map(|m| (UNIT.transform(m), if m.determinant() > 0. { 1 } else { -1 }))
        .collect();
    let mut xs: Vec<_> = rects.iter().flat_map(|(r, _)| [r.x0, r.x1]).collect();
    xs.sort_by(f32::total_cmp);
    xs.dedup();
    xs.windows(2)
        .map(|x| {
            let mut events: Vec<_> = rects
                .iter()
                .filter(|(r, _)| r.x0 <= x[0] && r.x1 >= x[1])
                .flat_map(|(r, w)| [(r.y0, *w), (r.y1, -*w)])
                .collect();
            events.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut spans = Vec::new();
            let mut winding = 0;
            let mut start = 0.;
            for group in events.chunk_by(|a, b| a.0 == b.0) {
                let y = group[0].0;
                let was = filled(winding, rule);
                winding += group.iter().map(|e| e.1).sum::<i32>();
                match (was, filled(winding, rule)) {
                    (false, true) => start = y,
                    (true, false) => spans.push((start, y)),
                    _ => {}
                }
            }
            Band {
                left: x[0],
                right: x[1],
                spans,
            }
        })
        .collect()
}
