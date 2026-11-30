use super::{AttachmentScanner, Inspection, MAX_ITEMS, Review, ScanResult, display_name, pages};
use pagebara_i18n::tr;
use pagebara_syntax::Document;
use std::io::{Cursor, Read};

const MAX_FILE: usize = 2 << 20;
const MAX_BYTES: usize = 16 << 20;
const MAX_DEPTH: usize = 3;

pub(super) fn inspect(
    doc: &Document,
    structure: &Inspection,
    r: &mut Review,
    stop: &impl Fn() -> bool,
    scanner: Option<&mut AttachmentScanner<'_>>,
) {
    if !doc.is_owner() && !doc.permissions().copy {
        if structure.found.attachments {
            r.skip(tr!(
                "Document permissions restrict attachment-content inspection."
            ));
        }
        return;
    }
    let mut scan = Scan {
        r,
        stop,
        scanner,
        pages: pages::Budget::default(),
        bytes: MAX_BYTES,
        items: MAX_ITEMS,
    };
    scan.files(doc, structure, "", 0);
}

struct Scan<'a, 'b, 'c, F> {
    r: &'a mut Review,
    scanner: Option<&'b mut AttachmentScanner<'c>>,
    pages: pages::Budget,
    stop: &'a F,
    bytes: usize,
    items: usize,
}

fn child(parent: &str, name: &str) -> String {
    if parent.is_empty() {
        name.to_owned()
    } else {
        format!("{parent} › {name}")
    }
}

impl<F: Fn() -> bool> Scan<'_, '_, '_, F> {
    fn note(&mut self, name: &str, message: String) {
        self.r
            .add(None, "attachment", tr!("Attachment {} · {}", name, message));
    }

    fn skipped(&mut self, name: &str, why: String) {
        self.note(name, why);
        self.r.skip(tr!(
            "Some attachment contents were not inspected. See attachment findings."
        ));
    }

    fn allowance(&mut self) -> Option<usize> {
        if (self.stop)() {
            return None;
        }
        if self.bytes == 0 || self.items == 0 {
            self.r.skip(tr!(
                "The attachment item or decoded-byte limit was reached."
            ));
            return None;
        }
        self.items -= 1;
        Some(self.bytes.min(MAX_FILE))
    }

    fn files(&mut self, doc: &Document, structure: &Inspection, parent: &str, depth: usize) {
        if structure.omitted_files {
            self.r.skip(tr!(
                "Some embedded-file references were unreadable or exceeded the attachment limit."
            ));
        }
        for (filename, id) in &structure.files {
            let Some(limit) = self.allowance() else { break };
            let label = if filename.is_empty() {
                tr!("object {}", id.num)
            } else {
                filename.clone()
            };
            let path = child(parent, &label);
            let obj = doc.get(*id);
            let Some(stream) = obj.as_deref().and_then(|o| o.as_stream()) else {
                self.unreadable(&path, tr!("Embedded stream could not be read."));
                continue;
            };
            if doc.raw(stream).len() > MAX_FILE {
                self.unreadable(&path, tr!("Encoded stream exceeds the size limit."));
                continue;
            }
            match doc.decode_bounded(stream, limit) {
                Ok(data) if !data.damaged && data.image.is_none() && data.data.len() <= limit => {
                    self.bytes -= data.data.len();
                    self.contents(&path, filename, data.data, depth);
                }
                _ => {
                    self.bytes -= limit;
                    self.unreadable(
                        &path,
                        tr!("Stream is unsupported, damaged or exceeds the decoded-byte limit."),
                    );
                }
            }
        }
    }

    fn malware_result(&mut self, path: &str, result: ScanResult) {
        let (category, label) = match result {
            ScanResult::Match(name) => {
                self.r.malware_matches += 1;
                (
                    "malware_match",
                    tr!("Malware signature found ({})", display_name(&name)),
                )
            }
            ScanResult::NoMatch => {
                self.r.malware_no_match += 1;
                ("malware_no_match", tr!("No malware signatures found."))
            }
            ScanResult::Skipped(reason) => {
                self.r.malware_skipped += 1;
                self.r.skip(tr!(
                    "Some attachments could not be scanned. See the attachment list."
                ));
                ("malware_skipped", tr!("Malware scan skipped. {}", reason))
            }
        };
        self.r.push(super::ReviewRow {
            label: tr!("Attachment {} · {}", path, label),
            page: None,
            attachment: Some(path.to_owned()),
            bounds: None,
            can_mark: false,
            category,
        });
    }

    fn unreadable(&mut self, path: &str, reason: String) {
        if self.scanner.is_some() {
            self.malware_result(path, ScanResult::Skipped(reason));
        } else {
            self.skipped(path, reason);
        }
    }

    fn contents(&mut self, path: &str, name: &str, bytes: Vec<u8>, depth: usize) {
        if (self.stop)() {
            return;
        }
        if let Some(scan) = &mut self.scanner {
            let result = scan(&bytes);
            self.malware_result(path, result);
        }
        let kind = kind(&bytes);
        self.note(path, tr!("Detected type: {}", kind.label()));
        if kind.mismatch(name) {
            self.r.add(
                None,
                "attachment_mismatch",
                tr!(
                    "Attachment {} · Filename extension differs from the detected file type.",
                    path
                ),
            );
        }
        if matches!(kind, Kind::Pdf | Kind::Zip) && depth >= MAX_DEPTH {
            self.skipped(path, tr!("Nested container reached the depth limit."));
            return;
        }
        match kind {
            Kind::Pdf => {
                match Document::open(bytes) {
                    Ok(doc) => {
                        if doc.is_encrypted() && !doc.permissions().copy && !doc.is_owner() {
                            self.skipped(path, tr!("Nested PDF restricts inspection."));
                            return;
                        }
                        let sub = super::super::inspect(&doc);
                        if sub.incomplete.is_some() {
                            self.skipped(
                                path,
                                tr!("Nested PDF structure could only be read in part."),
                            );
                            return;
                        }
                        self.note(path, tr!("Nested PDF: {} structural findings.", sub.total));
                        let mut nested = Review::default();
                        pages::inspect(&doc, &mut nested, &mut self.pages, self.stop);
                        self.r.total += nested.total - nested.rows.len();
                        self.r.attention_total += nested.attention_total
                            - nested.rows.iter().filter(|r| r.needs_attention()).count();
                        for mut row in nested.rows {
                            row.label = tr!("Attachment {} · {}", path, row.label);
                            row.attachment = Some(path.to_owned());
                            row.can_mark = false;
                            self.r.push(row);
                        }
                        for reason in nested.limits {
                            self.r.skip(tr!("Attachment {} · {}", path, reason));
                        }
                        for alert in &sub.security {
                            self.r.add(
                                None,
                                "security_action",
                                tr!("Attachment {} · {}", path, alert.detail),
                            );
                        }
                        for label in sub.findings.iter().take(8) {
                            self.note(path, label.clone());
                        }
                        if sub.total > 8 {
                            self.r.skip(tr!("Only the first eight structural findings per nested PDF are displayed."));
                        }
                        self.files(&doc, &sub, path, depth + 1);
                    }
                    Err(pagebara_syntax::Error::PasswordRequired(_)) => {
                        self.skipped(path, tr!("Nested PDF requires a password."))
                    }
                    Err(_) => self.skipped(path, tr!("Nested PDF could not be read.")),
                }
            }
            Kind::Zip => self.archive(path, &bytes, depth + 1),
            Kind::Rar | Kind::SevenZip | Kind::Ole => {
                self.skipped(path, tr!("This container format is identified only."))
            }
            Kind::Unknown => self.skipped(path, tr!("File type could not be identified.")),
            _ => {}
        }
    }

    fn archive(&mut self, path: &str, bytes: &[u8], depth: usize) {
        let Ok(mut archive) = zip::ZipArchive::new(Cursor::new(bytes)) else {
            self.skipped(path, tr!("ZIP directory could not be read."));
            return;
        };
        for i in 0..archive.len() {
            let Some(limit) = self.allowance() else { break };
            let Ok(entry) = archive.by_index_data(i) else {
                self.skipped(path, tr!("ZIP member metadata could not be read."));
                continue;
            };
            let name = display_name(&String::from_utf8_lossy(entry.name_raw()));
            let member = child(path, &name);
            if entry.is_dir() {
                continue;
            }
            if entry.encrypted() {
                self.unreadable(&member, tr!("Encrypted ZIP member was skipped."));
                continue;
            }
            if entry.size() > limit as u64 || !entry.is_file() {
                self.unreadable(
                    &member,
                    tr!("ZIP member exceeds the size limit or is not a regular file."),
                );
                continue;
            }
            let Ok(file) = archive.by_index(i) else {
                self.unreadable(
                    &member,
                    tr!("ZIP member compression is unsupported or unreadable."),
                );
                continue;
            };
            let mut out = Vec::new();
            let result = file.take(limit as u64 + 1).read_to_end(&mut out);
            self.bytes -= limit.min(out.len());
            if result.is_err() || out.len() > limit {
                self.unreadable(
                    &member,
                    tr!("ZIP member is damaged or exceeds the decoded-byte limit."),
                );
                continue;
            }
            self.contents(&member, &name, out, depth);
        }
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Pdf,
    Zip,
    Rar,
    SevenZip,
    Ole,
    Pe,
    Elf,
    Png,
    Jpeg,
    Gif,
    Text,
    Unknown,
}
impl Kind {
    fn label(self) -> String {
        match self {
            Self::Pdf => "PDF",
            Self::Zip => "ZIP",
            Self::Rar => "RAR",
            Self::SevenZip => "7-Zip",
            Self::Ole => "OLE compound document",
            Self::Pe => "Windows executable",
            Self::Elf => "ELF",
            Self::Png => "PNG",
            Self::Jpeg => "JPEG",
            Self::Gif => "GIF",
            Self::Text => return tr!("UTF-8 text"),
            Self::Unknown => return tr!("Unrecognized"),
        }
        .to_owned()
    }
    fn mismatch(self, name: &str) -> bool {
        let Some((_, ext)) = name.rsplit_once('.') else {
            return false;
        };
        let ext = ext.to_ascii_lowercase();
        let expected: &[&str] = match self {
            Self::Pdf => &["pdf"],
            Self::Zip => &[
                "zip", "jar", "apk", "docx", "xlsx", "pptx", "docm", "xlsm", "pptm", "odt", "epub",
                "ods", "odp",
            ],
            Self::Pe => &["exe", "dll", "scr", "sys", "ocx", "cpl"],
            Self::Png => &["png"],
            Self::Gif => &["gif"],
            Self::Rar => &["rar"],
            Self::SevenZip => &["7z"],
            Self::Ole => &["doc", "xls", "ppt", "msi", "msg", "ole"],
            Self::Jpeg => &["jpg", "jpeg", "jpe"],
            Self::Elf => return matches!(ext.as_str(), "pdf" | "jpg" | "png" | "txt" | "docx"),
            Self::Text => {
                return matches!(
                    ext.as_str(),
                    "pdf" | "png" | "jpg" | "jpeg" | "gif" | "zip" | "exe" | "dll"
                );
            }
            Self::Unknown => return false,
        };
        !expected.contains(&ext.as_str())
    }
}
fn kind(b: &[u8]) -> Kind {
    if b.starts_with(b"%PDF-") {
        Kind::Pdf
    } else if b.starts_with(b"PK\x03\x04") || b.starts_with(b"PK\x05\x06") {
        Kind::Zip
    } else if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        Kind::Png
    } else if b.starts_with(b"\xff\xd8\xff") {
        Kind::Jpeg
    } else if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
        Kind::Gif
    } else if b.starts_with(b"Rar!\x1a\x07") {
        Kind::Rar
    } else if b.starts_with(b"7z\xbc\xaf\x27\x1c") {
        Kind::SevenZip
    } else if b.starts_with(b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1") {
        Kind::Ole
    } else if b.starts_with(b"\x7fELF") {
        Kind::Elf
    } else if b.starts_with(b"MZ")
        && b.get(60..64)
            .and_then(|s| s.try_into().ok())
            .map(u32::from_le_bytes)
            .is_some_and(|n| {
                b.get(n as usize..)
                    .is_some_and(|v| v.starts_with(b"PE\0\0"))
            })
    {
        Kind::Pe
    } else if !b.is_empty()
        && std::str::from_utf8(b).is_ok_and(|s| {
            s.chars()
                .all(|c| !c.is_control() || matches!(c, '\t' | '\r' | '\n'))
        })
    {
        Kind::Text
    } else {
        Kind::Unknown
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    fn archive(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in files {
            w.start_file(
                *name,
                zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Deflated),
            )
            .unwrap();
            w.write_all(data).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    #[test]
    fn nested_containers_share_item_byte_and_depth_limits() {
        let pdf = crate::test_pdf::text(&["Public example"]);
        let inner = archive(&[("inner.pdf", &pdf)]);
        let outer = archive(&[("folder/nested.zip", &inner), ("another.txt", b"example")]);
        let scan = |bytes, items, depth| {
            let mut r = Review::default();
            Scan {
                r: &mut r,
                scanner: None,
                pages: pages::Budget::default(),
                stop: &|| false,
                bytes,
                items,
            }
            .contents("outer.zip", "outer.zip", outer.clone(), depth);
            r
        };
        let all = scan(MAX_BYTES, MAX_ITEMS, 0);
        assert!(all.limits.is_empty(), "{:?}", all.limits);
        assert!(
            all.rows
                .iter()
                .any(|r| r.label.contains("inner.pdf") && r.label.contains("Nested PDF:"))
        );
        for limited in [
            scan(MAX_BYTES, 1, 0),
            scan(4, MAX_ITEMS, 0),
            scan(MAX_BYTES, MAX_ITEMS, MAX_DEPTH),
        ] {
            assert!(!limited.limits.is_empty());
            assert!(!limited.rows.iter().any(|r| r.label.contains("Nested PDF:")));
        }
    }
    #[test]
    fn unreadable_resources_and_passwords_are_reported() {
        let mut doc = Document::open(crate::test_pdf::text(&["Example"])).unwrap();
        doc.set_password("password", "owner", pagebara_syntax::Permissions::ALL)
            .unwrap();
        let mut report = Review::default();
        let mut scan = Scan {
            r: &mut report,
            scanner: None,
            pages: pages::Budget::default(),
            stop: &|| false,
            bytes: MAX_BYTES,
            items: MAX_ITEMS,
        };
        scan.contents("locked.pdf", "locked.pdf", doc.save_full().unwrap(), 0);
        scan.contents("bad.zip", "bad.zip", b"PK\x03\x04".to_vec(), 0);
        assert!(
            report
                .rows
                .iter()
                .any(|r| r.label.contains("requires a password"))
        );
        assert!(
            report
                .rows
                .iter()
                .any(|r| r.label.contains("directory could not be read"))
        );
        assert!(!report.limits.is_empty());
    }
}
