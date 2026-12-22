//! The label that is being edited: its selection, history and file name.

use crate::error::Result;
use crate::label::{Element, Kind, Label};
use crate::render::{Bitmap, render};

const UNDO_STEPS: usize = 100;

pub struct Document {
    pub label: Label,
    /// The template it was opened from or saved to.
    pub name: Option<String>,
    pub selection: Option<usize>,
    /// Goes up with every change, to know when to draw again.
    pub version: u64,
    saved: Label,
    /// The newest state in the history. The label may be ahead of it.
    current: Label,
    undo: Vec<Label>,
    redo: Vec<Label>,
}

impl Document {
    pub fn new(label: Label, name: Option<String>, version: u64) -> Self {
        Self {
            saved: label.clone(),
            current: label.clone(),
            label,
            name,
            selection: None,
            version,
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }

    pub fn selected(&mut self) -> Option<&mut Element> {
        self.label.elements.get_mut(self.selection?)
    }

    // History

    /// Note that the label was changed.
    pub fn touch(&mut self) {
        self.version += 1;
    }

    /// Record the current state as an undo step, if anything changed.
    pub fn remember(&mut self) {
        if self.label != self.current {
            let before = std::mem::replace(&mut self.current, self.label.clone());
            self.undo.push(before);
            if self.undo.len() > UNDO_STEPS {
                self.undo.remove(0);
            }
            self.redo.clear();
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty() || self.label != self.current
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty() && self.label == self.current
    }

    pub fn undo(&mut self) {
        self.remember();
        if let Some(label) = self.undo.pop() {
            self.redo.push(std::mem::replace(&mut self.current, label));
            self.show_current();
        }
    }

    pub fn redo(&mut self) {
        self.remember();
        if let Some(label) = self.redo.pop() {
            self.undo.push(std::mem::replace(&mut self.current, label));
            self.show_current();
        }
    }

    fn show_current(&mut self) {
        self.label = self.current.clone();
        self.selection = None;
        self.touch();
    }

    pub fn is_modified(&self) -> bool {
        self.label != self.saved
    }

    pub fn mark_saved(&mut self, name: String) {
        self.remember();
        self.saved = self.label.clone();
        self.name = Some(name);
    }

    // Elements

    pub fn add(&mut self, kind: Kind) {
        let (w, h) = match kind {
            Kind::Text(_) => (30.0, 7.0),
            Kind::Qr(_) => (18.0, 18.0),
            Kind::Barcode(_) => (40.0, 12.0),
            Kind::Picture(_) => (20.0, 15.0),
            Kind::Rect(_) => (25.0, 12.0),
            Kind::Line(_) => (30.0, 1.0),
        };
        let (width, height) = (self.label.width, self.label.height);
        let (w, h) = (f64::min(w, width - 2.0), f64::min(h, height - 2.0));
        // Step new elements down so that they do not hide each other.
        let offset = 2.0 + 2.0 * (self.label.elements.len() % 6) as f64;
        self.insert(Element::new(offset.min(width - w), offset.min(height - h), w, h, kind));
    }

    fn insert(&mut self, element: Element) {
        self.label.elements.push(element);
        self.selection = Some(self.label.elements.len() - 1);
        self.changed();
    }

    fn changed(&mut self) {
        self.touch();
        self.remember();
    }

    pub fn duplicate(&mut self) {
        if let Some(mut element) = self.selected().cloned() {
            element.x += 2.0;
            element.y += 2.0;
            self.insert(element);
        }
    }

    pub fn delete(&mut self) {
        if let Some(index) = self.selection.take() {
            self.label.elements.remove(index);
            self.changed();
        }
    }

    pub fn reorder(&mut self, to_front: bool) {
        if let Some(index) = self.selection {
            let element = self.label.elements.remove(index);
            let target = if to_front { self.label.elements.len() } else { 0 };
            self.label.elements.insert(target, element);
            self.selection = Some(target);
            self.changed();
        }
    }
}

/// What the label looks like with its example values.
pub struct Preview {
    pub image: Bitmap,
    /// Elements that cannot be drawn.
    pub broken: Vec<usize>,
    /// Why the first of them cannot be drawn, or nothing.
    pub problem: String,
}

impl Preview {
    pub fn new(label: &Label) -> Self {
        let mut filled = label.fill_samples();
        if let Ok(image) = render(&filled) {
            return Self { image, broken: Vec::new(), problem: String::new() };
        }
        let (mut broken, mut problem) = (Vec::new(), String::new());
        let mut drawable = Vec::new();
        for (index, element) in std::mem::take(&mut filled.elements).into_iter().enumerate() {
            filled.elements = vec![element.clone()];
            match render(&filled) {
                Ok(_) => drawable.push(element),
                Err(error) => {
                    broken.push(index);
                    if problem.is_empty() {
                        problem = error.to_string();
                    }
                }
            }
        }
        filled.elements = drawable;
        let image: Result<Bitmap> = render(&filled);
        Self { image: image.expect("the rest can be drawn"), broken, problem }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document() -> Document {
        Document::new(Label::default(), None, 0)
    }

    #[test]
    fn every_element_can_be_added_and_undone() {
        let mut document = document();
        for name in Kind::NAMES {
            document.add(Kind::new(name).unwrap());
            assert_eq!(document.selected().unwrap().kind.name(), name);
            document.label.validate().unwrap();
        }
        for _ in Kind::NAMES {
            document.undo();
        }
        assert!(document.label.elements.is_empty() && !document.can_undo());
        assert!(!document.is_modified());
        document.redo();
        assert_eq!(document.label.elements[0].kind.name(), "text");
        assert_eq!(document.label.elements.len(), 1);
    }

    #[test]
    fn changes_between_steps_are_one_step() {
        let mut document = document();
        document.add(Kind::new("qr").unwrap());
        for x in [5.0, 6.0, 7.0] {
            document.selected().unwrap().x = x;
        }
        document.undo();
        assert_eq!(document.label.elements[0].x, 2.0);
        document.redo();
        assert_eq!(document.label.elements[0].x, 7.0);
    }

    #[test]
    fn order_and_copies() {
        let mut document = document();
        document.add(Kind::new("qr").unwrap());
        document.add(Kind::new("line").unwrap());
        document.duplicate();
        document.reorder(false);
        let names = |document: &Document| -> Vec<_> {
            document.label.elements.iter().map(|element| element.kind.name()).collect()
        };
        assert_eq!(names(&document), ["line", "qr", "line"]);
        assert_eq!(document.selection, Some(0));
        document.delete();
        assert_eq!((names(&document), document.selection), (vec!["qr", "line"], None));
    }

    #[test]
    fn elements_that_cannot_be_drawn_are_reported() {
        let mut document = document();
        document.add(Kind::new("text").unwrap());
        document.add(Kind::new("barcode").unwrap());
        document.selected().unwrap().w = 2.0;
        let preview = Preview::new(&document.label);
        assert_eq!(preview.broken, [1]);
        assert!(preview.problem.contains("too narrow"));
        assert!(preview.image.rows().flatten().any(|dot| *dot));
    }
}
