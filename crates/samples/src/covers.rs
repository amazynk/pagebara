//! Synthetic page content for testing the distinction between overpainting and redaction.
use super::Pdf;

const TEXT: &str = "BT /F1 12 Tf 1 0 0 1 30 80 Tm (Sample private text) Tj ET";
const IMAGE: &str = "q 145 0 0 26 24 72 cm /Picture Do Q";
const PALE: &str = "q 0.93 0.96 1 rg 24 72 145 26 re f Q";
const OCR: &str = "q BT /F1 12 Tf 3 Tr 30 80 Td (Sample OCR text) Tj ET Q";

const HELLO: &str = "BT /F1 16 Tf 30 60 Td (HELLO) Tj ET";
const SEARCHABLE: &str = "q BT /F1 16 Tf 3 Tr 30 60 Td (HELLO) Tj ET Q";
const SCAN: &str = "q 128 0 0 64 16 40 cm /Scan Do Q";
const BLOCK: &str = "q 1 g 20 50 90 30 re f Q";

#[derive(Clone, Copy)]
struct Square<'a> {
    fields: &'a str,
    appearance: Option<&'a str>,
    form_fields: &'a str,
    states: bool,
}

const SQUARE: Square<'static> = Square {
    fields: "/F 4 /IC [1 1 1]",
    appearance: Some("1 g 0 0 90 30 re f"),
    form_fields: "/BBox [0 0 90 30]",
    states: false,
};

type SamplePage<'a> = (String, Option<Square<'a>>);

fn export_cases() -> [SamplePage<'static>; 5] {
    [
        (format!("{HELLO} q 1 g 20 59.5 90 12.6 re f Q"), None),
        (format!("{SCAN} {SEARCHABLE} {BLOCK}"), None),
        (HELLO.into(), Some(SQUARE)),
        (
            format!("{HELLO} q 1 g 20 50 90 30 re 20 88 90 12 re f Q"),
            None,
        ),
        (
            format!("{HELLO} q /Cal cs 1 1 1 scn 20 50 90 30 re f Q"),
            None,
        ),
    ]
}

// A one-bit scan of HELLO, aligned with the invisible word on the searchable page.
fn scan_image(pdf: &mut Pdf) -> usize {
    use std::fmt::Write;
    let letters = [
        [17, 17, 31, 17, 17],
        [31, 16, 30, 16, 31],
        [16, 16, 16, 16, 31],
        [16, 16, 16, 16, 31],
        [14, 17, 17, 17, 14],
    ];
    let mut pixels = [[255u8; 16]; 64];
    for (i, letter) in letters.iter().enumerate() {
        for (y, row) in letter.iter().enumerate() {
            for x in 0..5 {
                if row & (16 >> x) == 0 {
                    continue;
                }
                for dy in 0..2 {
                    for dx in 0..2 {
                        let col = 14 + i * 11 + x * 2 + dx;
                        pixels[34 + y * 2 + dy][col / 8] &= !(128 >> (col % 8));
                    }
                }
            }
        }
    }
    let mut hex = String::new();
    for byte in pixels.iter().flatten() {
        write!(hex, "{byte:02x}").unwrap();
    }
    hex.push('>');
    pdf.add(format!("<< /Type /XObject /Subtype /Image /Width 128 /Height 64 /ColorSpace /DeviceGray /BitsPerComponent 1 /Filter /ASCIIHexDecode /Length {} >>stream\n{hex}\nendstream",hex.len()))
}

#[cfg(test)]
fn document(pages: &[String]) -> Vec<u8> {
    build_pages(&pages.iter().map(|s| (s.clone(), None)).collect::<Vec<_>>())
}

fn build_pages(pages: &[SamplePage<'_>]) -> Vec<u8> {
    let mut pdf = Pdf::default();
    let catalog = pdf.reserve();
    let tree = pdf.reserve();
    let info = pdf.add("<< /Title (Sharing review examples) >>".into());
    let font = pdf.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into());
    let bitmap = |extra: &str| {
        format!(
            "<< /Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length 9 {extra} >>stream\ncde1e1cd>\nendstream"
        )
    };
    let image = pdf.add(bitmap(""));
    let masked = pdf.add(bitmap("/Mask [0 255]"));
    let soft = pdf.add(bitmap(&format!("/SMask {image} 0 R")));
    let scan = scan_image(&mut pdf);
    let resources = pdf.add(format!("<< /Font << /F1 {font} 0 R >> /ColorSpace << /Cal [/CalRGB << /WhitePoint [0.9505 1 1.089] >>] /Gray [/CalGray << /WhitePoint [1 1 1] >>] /Index [/Indexed /DeviceRGB 1 <000000ffffff>] /Spot [/Separation /None /DeviceGray << >>] /NoInks [/DeviceN [/None /None] /DeviceRGB << >>] >> /XObject << /Scan {scan} 0 R /Picture {image} 0 R /Masked {masked} 0 R /Soft {soft} 0 R >> /ExtGState << /Half << /ca 0.5 >> /Clear << /ca 0 >> /Blend << /BM /Multiply >> >> >>"));
    let mut kids = Vec::new();
    for (ops, square) in pages {
        let annots = square.map_or_else(String::new, |s| {
            let ap = s.appearance.map_or_else(String::new, |ops| {
                let form = pdf.add(format!(
                    "<< /Type /XObject /Subtype /Form {} /Length {} >>stream\n{ops}\nendstream",
                    s.form_fields,
                    ops.len()
                ));
                if s.states {
                    format!("/AP << /N << /On {form} 0 R >> >>")
                } else {
                    format!("/AP << /N {form} 0 R >>")
                }
            });
            let annot = pdf.add(format!(
                "<< /Type /Annot /Subtype /Square /Rect [20 50 110 80] {} {ap} >>",
                s.fields
            ));
            format!("/Annots [{annot} 0 R]")
        });
        let stream = pdf.stream(ops);
        kids.push(format!("{} 0 R", pdf.add(format!("<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 220 160] /Resources {resources} 0 R /Contents {stream} 0 R {annots} >>"))));
    }
    pdf.set(
        tree,
        format!(
            "<< /Type /Pages /Count {} /Kids [{}] >>",
            kids.len(),
            kids.join(" ")
        ),
    );
    pdf.set(catalog, format!("<< /Type /Catalog /Pages {tree} 0 R >>"));
    pdf.finish(catalog, info)
}

pub(super) fn sample() -> Vec<u8> {
    let mut pages = vec![
        (format!("{TEXT} {IMAGE}"), None),
        (format!("{TEXT} {PALE}"), None),
        (format!("{IMAGE} {OCR}"), None),
    ];
    pages.extend(export_cases());
    build_pages(&pages)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pagebara_app_core::sharing::{Choices, clean, review};
    use pagebara_syntax::Document;

    #[test]
    fn warns_before_export_and_recovers_each_word_from_the_verified_copy() {
        for (name, page) in [
            "tight glyph ink",
            "covered OCR",
            "square appearance",
            "compound fill",
            "calibrated color",
        ]
        .into_iter()
        .zip(export_cases())
        {
            let original = Document::open(build_pages(&[page])).unwrap();
            let copy = clean(
                &original,
                Choices {
                    metadata: true,
                    attachments: true,
                    actions: true,
                },
                &[],
            )
            .unwrap();
            for doc in [&original, &copy] {
                let report = review(doc, || false);
                assert!(report.limits.is_empty(), "{name}: {:?}", report.limits);
                assert!(
                    report
                        .export_warning()
                        .contains("solid rectangle on page 1"),
                    "{name}: {report:?}"
                );
                assert!(
                    report
                        .rows
                        .iter()
                        .any(|r| r.category == "redaction" && r.bounds.is_some()),
                    "{name}"
                );
            }
            let (text, partial) =
                pagebara_render::background::index_text(&copy, 4096, 4096, || false);
            assert!(!partial && text[0].contains("HELLO"), "{name}: {text:?}");
        }
    }

    #[test]
    fn distinguishes_ink_ocr_order_colors_and_compound_holes() {
        let h = "BT /F1 16 Tf 30 60 Td (H) Tj ET";
        let cases = [
            (
                "only font margin",
                format!("{h} 20 56.5 40 2.5 re f"),
                false,
            ),
            ("only bottom half", format!("{h} 20 59 40 6 re f"), false),
            ("OCR without scan", format!("{SEARCHABLE} {BLOCK}"), false),
            (
                "scan above cover",
                format!("{SEARCHABLE} {BLOCK} {SCAN}"),
                false,
            ),
            (
                "OCR then scan then cover",
                format!("{SEARCHABLE} {SCAN} {BLOCK}"),
                true,
            ),
            (
                "OCR added after overpainting",
                format!("{SCAN} {BLOCK} {SEARCHABLE}"),
                true,
            ),
            (
                "cover next to OCR",
                format!("{SCAN} {SEARCHABLE} 115 50 14 30 re f"),
                false,
            ),
            (
                "localized image over searchable scan",
                format!("{SCAN} {SEARCHABLE} q 90 0 0 30 20 50 cm /Picture Do Q"),
                true,
            ),
            (
                "same scan painted twice",
                format!("{SCAN} {SEARCHABLE} {SCAN}"),
                false,
            ),
            (
                "entire scan repainted",
                format!("{SCAN} {SEARCHABLE} 16 40 128 64 re f"),
                false,
            ),
            (
                "even-odd hole",
                format!("{HELLO} 0 0 180 120 re 20 50 90 30 re f*"),
                false,
            ),
            (
                "hole in one glyph",
                format!("{h} 20 50 90 30 re 32 62 1 1 re f*"),
                false,
            ),
            (
                "opposite winding hole",
                format!("{HELLO} 0 0 180 120 re 110 50 -90 30 re f"),
                false,
            ),
            (
                "same winding interior",
                format!("{HELLO} 0 0 180 120 re 20 50 90 30 re f"),
                true,
            ),
            (
                "gap between rectangles",
                format!("{HELLO} 0 0 20 110 re 115 0 30 110 re f*"),
                false,
            ),
            (
                "touching rectangles cover one glyph",
                format!("{h} 20 50 15 30 re 35 55 20 25 re f*"),
                true,
            ),
            (
                "transformed compound fill",
                format!("{HELLO} q 1 0 0.2 1 -12 0 cm 20 50 90 30 re 20 90 90 12 re f Q"),
                true,
            ),
            (
                "clip excludes painted band",
                format!("{HELLO} q 0 0 180 120 re 20 50 90 30 re W* n {BLOCK} Q"),
                false,
            ),
            (
                "calibrated gray",
                format!("{HELLO} /Gray cs 1 scn 20 50 90 30 re f"),
                true,
            ),
            (
                "indexed white",
                format!("{HELLO} /Index cs 1 scn 20 50 90 30 re f"),
                true,
            ),
            (
                "nonmarking spot",
                format!("{HELLO} /Spot cs 1 scn 20 50 90 30 re f"),
                false,
            ),
            (
                "nonmarking DeviceN",
                format!("{HELLO} /NoInks cs 1 1 scn 20 50 90 30 re f"),
                false,
            ),
        ];
        for (name, ops, warn) in cases {
            let doc = Document::open(document(&[ops])).unwrap();
            let report = review(&doc, || false);
            assert_eq!(
                report.covered_text_page.is_some(),
                warn,
                "{name}: {report:?}"
            );
        }
    }

    #[test]
    fn follows_the_visible_square_appearance_and_its_actual_paint() {
        for (name, square, warn) in [
            (
                "hidden",
                Square {
                    fields: "/F 2",
                    ..SQUARE
                },
                false,
            ),
            (
                "invisible",
                Square {
                    fields: "/F 1",
                    ..SQUARE
                },
                false,
            ),
            (
                "no view",
                Square {
                    fields: "/F 32",
                    ..SQUARE
                },
                false,
            ),
            (
                "annotation opacity",
                Square {
                    fields: "/CA 0.5",
                    ..SQUARE
                },
                false,
            ),
            (
                "appearance opacity",
                Square {
                    appearance: Some("/Half gs 0 0 90 30 re f"),
                    ..SQUARE
                },
                false,
            ),
            (
                "outline only",
                Square {
                    appearance: Some("0 0 90 30 re S"),
                    ..SQUARE
                },
                false,
            ),
            (
                "paint away from word",
                Square {
                    appearance: Some("0 25 90 5 re f"),
                    ..SQUARE
                },
                false,
            ),
            (
                "rotated and translated form",
                Square {
                    form_fields: "/BBox [10 20 40 110] /Matrix [0 1 -1 0 160 15]",
                    appearance: Some("10 20 30 90 re f"),
                    ..SQUARE
                },
                true,
            ),
            (
                "selected appearance",
                Square {
                    states: true,
                    fields: "/AS /On",
                    ..SQUARE
                },
                true,
            ),
            (
                "inactive appearance",
                Square {
                    states: true,
                    fields: "/AS /Off",
                    ..SQUARE
                },
                false,
            ),
            (
                "square with interior only",
                Square {
                    appearance: None,
                    ..SQUARE
                },
                true,
            ),
            (
                "square without interior",
                Square {
                    appearance: None,
                    fields: "/C [0 0 0]",
                    ..SQUARE
                },
                false,
            ),
        ] {
            let doc = Document::open(build_pages(&[(HELLO.into(), Some(square))])).unwrap();
            let report = review(&doc, || false);
            assert_eq!(
                report.covered_text_page.is_some(),
                warn,
                "{name}: {report:?}"
            );
        }
    }

    #[test]
    fn classifies_generated_overlays_and_control_pages() {
        let cases = [
            (
                "white rectangle",
                format!("{TEXT} q 1 g 24 72 145 26 re f Q"),
                true,
            ),
            ("pale RGB rectangle", format!("{TEXT} {PALE}"), true),
            (
                "CMYK rectangle",
                format!("{TEXT} q 0.1 0 0 0 k 24 72 145 26 re f Q"),
                true,
            ),
            (
                "black rectangle",
                format!("{TEXT} q 0 g 24 72 145 26 re f Q"),
                true,
            ),
            ("image", format!("{TEXT} {IMAGE}"), true),
            (
                "inline image",
                format!(
                    "{TEXT} q 145 0 0 26 24 72 cm BI /W 1 /H 1 /BPC 8 /CS /G /F /AHx ID aa> EI Q"
                ),
                true,
            ),
            (
                "turned image",
                format!("{TEXT} q 0 26 -145 0 169 72 cm /Picture Do Q"),
                true,
            ),
            (
                "clipped image over text",
                format!("{TEXT} q 26 70 70 35 re W n {IMAGE} Q"),
                true,
            ),
            (
                "restored clip",
                format!("{TEXT} q 1 1 3 3 re W n {PALE} Q {IMAGE}"),
                true,
            ),
            (
                "sheared pale rectangle",
                format!("{TEXT} q 1 0 0.25 1 -20 0 cm {PALE} Q"),
                true,
            ),
            (
                "implicitly closed rectangle",
                format!("{TEXT} 1 g 24 72 m 169 72 l 169 98 l 24 98 l f"),
                true,
            ),
            ("plain text", TEXT.into(), false),
            ("rectangle background", format!("{PALE} {TEXT}"), false),
            ("image background", format!("{IMAGE} {TEXT}"), false),
            ("OCR above scan", format!("{IMAGE} {OCR}"), false),
            ("OCR below scan", format!("{OCR} {IMAGE}"), false),
            (
                "zero-opacity text below scan",
                format!("q /Clear gs {TEXT} Q {IMAGE}"),
                false,
            ),
            (
                "link-sized neighboring image",
                format!("{TEXT} q 40 0 0 20 160 42 cm /Picture Do Q"),
                false,
            ),
            (
                "translucent fill",
                format!("{TEXT} q /Half gs {PALE} Q"),
                false,
            ),
            (
                "translucent image",
                format!("{TEXT} q /Half gs {IMAGE} Q"),
                false,
            ),
            (
                "blended image",
                format!("{TEXT} q /Blend gs {IMAGE} Q"),
                false,
            ),
            (
                "color-keyed image",
                format!("{TEXT} {}", IMAGE.replace("/Picture", "/Masked")),
                false,
            ),
            (
                "soft-masked image",
                format!("{TEXT} {}", IMAGE.replace("/Picture", "/Soft")),
                false,
            ),
            (
                "clipped-out fill",
                format!("{TEXT} q 1 1 3 3 re W n {PALE} Q"),
                false,
            ),
            (
                "clipped-out text",
                format!("q 1 1 3 3 re W n {TEXT} Q {IMAGE}"),
                false,
            ),
            (
                "sheared image misses text inside its bounding box",
                "BT /F1 10 Tf 28 88 Td (A) Tj ET q 90 0 75 50 24 60 cm /Picture Do Q".into(),
                false,
            ),
        ];
        let contents: Vec<_> = cases.iter().map(|(_, s, _)| s.clone()).collect();
        let doc = Document::open(document(&contents)).unwrap();
        let report = review(&doc, || false);
        assert_eq!(report.structure.incomplete, None);
        assert!(report.limits.is_empty(), "{:?}", report.limits);
        for (i, (name, _, expected)) in cases.iter().enumerate() {
            let found = report
                .rows
                .iter()
                .any(|r| r.page == Some(i) && r.category == "redaction");
            assert_eq!(found, *expected, "{name}");
        }
        for (i, (name, _, _)) in cases.iter().enumerate().filter(|(_, (name, _, _))| {
            name.contains("OCR") || name.starts_with("zero-opacity text")
        }) {
            assert!(
                report
                    .rows
                    .iter()
                    .any(|r| r.page == Some(i) && r.category == "invisible_text"),
                "{name}"
            );
        }
        assert!(
            report
                .export_warning()
                .contains("solid rectangle on page 1")
        );
        assert!(!report.json().contains("Sample private text"));
    }

    #[test]
    fn searchable_scan_from_the_ocr_writer_is_informational() {
        use pagebara_content::Point;
        use pagebara_ocr::{Line, PageText, Word, add_text_layer};
        let mut scan = Document::open(document(&[IMAGE.into()])).unwrap();
        let recognized = Word {
            text: "Searchable".into(),
            quad: [
                Point::new(30., 72.),
                Point::new(100., 72.),
                Point::new(100., 95.),
                Point::new(30., 95.),
            ],
            confidence: 1.,
            cuts: vec![],
        };
        add_text_layer(
            &mut scan,
            &[PageText {
                page: 0,
                lines: vec![Line {
                    words: vec![recognized],
                }],
            }],
        )
        .unwrap();
        let report = review(&scan, || false);
        assert!(report.rows.iter().any(|r| r.category == "invisible_text"));
        assert_eq!(report.attention_total, 0);
        assert!(report.export_warning().is_empty());
        assert!(
            pagebara_render::background::index_text(&scan, 4096, 4096, || false).0[0]
                .contains("Searchable")
        );
    }

    #[test]
    fn reports_skipped_compound_fills_and_still_checks_the_next_fill() {
        let compound = "20 50 90 30 re ".repeat(33);
        let doc = Document::open(document(&[format!("{HELLO} {compound} f {BLOCK}")])).unwrap();
        let report = review(&doc, || false);
        assert!(report.limits.iter().any(|l| l.contains("complex fills")));
        assert!(
            report
                .export_warning()
                .contains("solid rectangle on page 1")
        );
    }

    #[test]
    fn reports_when_the_overlay_limit_is_reached() {
        let mut content = TEXT.to_string();
        for i in 0..33 {
            content.push_str(&format!(
                " q 1 g {} 72 145 26 re f Q",
                24. + f64::from(i) / 2.
            ));
        }
        let doc = Document::open(document(&[content])).unwrap();
        let report = review(&doc, || false);
        assert_eq!(
            report
                .rows
                .iter()
                .filter(|r| r.category == "redaction")
                .count(),
            32
        );
        assert!(
            report
                .limits
                .iter()
                .any(|l| l.contains("per-page review limit"))
        );
    }

    #[test]
    fn separate_overlays_have_locations_and_survive_copy_until_redacted() {
        let ops = format!("{TEXT} {IMAGE} {IMAGE} q 1 0 0 1 0 45 cm {TEXT} {PALE} Q");
        let original = Document::open(document(&[ops])).unwrap();
        let mut copy = clean(
            &original,
            Choices {
                metadata: true,
                actions: true,
                attachments: true,
            },
            &[],
        )
        .unwrap();
        let inspect = |doc: &Document| review(doc, || false);
        let report = inspect(&copy);
        let rows: Vec<_> = report
            .rows
            .iter()
            .filter(|row| row.category == "redaction")
            .collect();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].bounds, Some([24., 72., 169., 98.]));
        assert_eq!(rows[1].bounds, Some([24., 117., 169., 143.]));
        assert!(report.export_warning().contains("image on page 1"));
        let text = |doc: &Document| {
            pagebara_render::background::index_text(doc, 4096, 4096, || false)
                .0
                .join("")
        };
        assert_eq!(text(&copy).matches("Sample private text").count(), 2);
        let marks: Vec<_> = rows
            .iter()
            .map(|r| {
                let [x0, y0, x1, y1] = r.bounds.unwrap();
                (
                    0,
                    pagebara_redact::Mark::rect(pagebara_redact::Rect::new(x0, y0, x1, y1)),
                )
            })
            .collect();
        pagebara_redact::apply_marks(&mut copy, &marks, &Default::default()).unwrap();
        assert!(inspect(&copy).export_warning().is_empty());
        assert!(!text(&copy).contains("Sample private text"));
    }
}
