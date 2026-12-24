//! コメント。

use crate::formatting::template::layout::Layout;

pub fn comment<'a>(layout: &mut Layout<'a>, text: &'a str) {
    layout.verbatim(text);
}
