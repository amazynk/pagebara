//! Keys in PDF resource maps are names chosen by the author. Their values are ordinary
//! PDF objects and can have metadata or actions of their own.

use pagebara_syntax::{Document, Object};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DictionaryRole {
    #[default]
    Object,
    Resources,
    Names,
}

impl DictionaryRole {
    pub fn child(self, key: &[u8]) -> Self {
        match (self, key) {
            (Self::Object, b"Resources" | b"DR") => Self::Resources,
            (
                Self::Resources,
                b"Font" | b"XObject" | b"ExtGState" | b"ColorSpace" | b"Pattern" | b"Shading"
                | b"Properties",
            ) => Self::Names,
            _ => Self::Object,
        }
    }
}

/// Direct maps inherit their role from their key. Record indirect maps before a walk so
/// their interpretation is independent of the order of object numbers.
#[derive(Debug, Default)]
pub struct ResourceMaps(HashMap<u32, DictionaryRole>);

impl ResourceMaps {
    pub fn find(doc: &Document, objects: &[u32], mut remaining: usize) -> Option<Self> {
        let mut maps = Self::default();
        for &n in objects {
            if let Some(obj) = doc.reference(n).and_then(|r| doc.get(r)) {
                maps.visit(doc, &obj, &mut remaining)?;
            }
        }
        Some(maps)
    }

    pub fn role(&self, num: u32) -> DictionaryRole {
        self.0.get(&num).copied().unwrap_or_default()
    }

    fn visit(&mut self, doc: &Document, obj: &Object, remaining: &mut usize) -> Option<()> {
        *remaining = remaining.checked_sub(1)?;
        let d = match obj {
            Object::Array(items) => {
                return items.iter().try_for_each(|v| self.visit(doc, v, remaining));
            }
            Object::Dict(d) => d,
            Object::Stream(s) => &s.dict,
            _ => return Some(()),
        };
        for (key, value) in d.iter() {
            if matches!(key.as_bytes(), b"Resources" | b"DR") {
                self.resources(doc, value, remaining)?;
            }
            self.visit(doc, value, remaining)?;
        }
        Some(())
    }

    fn resources(&mut self, doc: &Document, value: &Object, remaining: &mut usize) -> Option<()> {
        if let Some(r) = value.as_objref()
            && self.0.insert(r.num, DictionaryRole::Resources) == Some(DictionaryRole::Resources)
        {
            return Some(());
        }
        let resolved = doc.resolve(value);
        if let Some(d) = resolved.as_dict() {
            for (k, v) in d.iter() {
                *remaining = remaining.checked_sub(1)?;
                if DictionaryRole::Resources.child(k.as_bytes()) == DictionaryRole::Names
                    && let Some(r) = v.as_objref()
                {
                    self.0.insert(r.num, DictionaryRole::Names);
                }
            }
        }
        Some(())
    }
}
