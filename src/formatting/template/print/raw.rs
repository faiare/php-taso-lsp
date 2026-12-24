//! 中身を HTML として読まない要素。

use super::element;
use crate::formatting::template::display;
use crate::formatting::template::layout::Layout;
use crate::formatting::template::tree::Tag;

pub fn raw<'a>(layout: &mut Layout<'a>, tag: &Tag<'a>, text: &'a str) {
    element::opening(layout, tag);
    if display::is_preformatted(tag.name) {
        layout.literal(text);
    } else if !text.trim().is_empty() {
        layout.verbatim(text);
    }
    element::closing(layout, display::fixed(tag.name));
}
