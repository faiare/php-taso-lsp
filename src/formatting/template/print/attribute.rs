//! 属性。

use super::{block, php};
use crate::formatting::template::layout::Layout;
use crate::formatting::template::tree::{Attribute, Value};

/// 名前の後ろから、`>` か `/>` の手前まで。
pub fn attributes<'a>(layout: &mut Layout<'a>, attributes: &[Attribute<'a>], is_closed: bool) {
    // 1 つだけなら、長くても名前と同じ行に置く。
    if let [only] = attributes {
        layout.text(" ");
        attribute(layout, only);
    } else {
        layout.indent(|layout| {
            let mut depth = 0_usize;
            for item in attributes {
                // `@if (…) class="a" @endif` は、1 つの行に続ける。
                if depth == 0 {
                    layout.line();
                } else {
                    layout.fill();
                }
                depth = match block_part(item) {
                    Some(true) => depth + 1,
                    Some(false) => depth.saturating_sub(1),
                    None => depth,
                };
                attribute(layout, item);
            }
        });
    }
    match (attributes.len(), is_closed) {
        (0 | 1, true) => layout.text(" "),
        (0 | 1, false) => {}
        (_, true) => layout.line(),
        (_, false) => layout.soft_line(),
    }
}

/// ブロックを始めるディレクティブなら `true`、終えるものなら `false`。
fn block_part(attribute: &Attribute) -> Option<bool> {
    let Attribute::Directive(directive) = attribute else {
        return None;
    };
    let name = directive.name.to_ascii_lowercase();
    let opens = [
        "if", "unless", "isset", "foreach", "for", "auth", "guest", "can",
    ];
    if name.starts_with("end") {
        Some(false)
    } else {
        opens.contains(&name.as_str()).then_some(true)
    }
}

fn attribute<'a>(layout: &mut Layout<'a>, attribute: &Attribute<'a>) {
    match attribute {
        Attribute::Plain { name, value } => {
            layout.hugged(*name);
            if let Some(Value { quote, text }) = value {
                // 値が引用符を含むなら、書かれた引用符のままにする。
                let quote = match quote {
                    Some('\'') if text.contains('"') => "'",
                    None if text.contains(['"', '{', '<']) => "",
                    _ => "\"",
                };
                layout.text("=");
                layout.text(quote);
                layout.hugged(*text);
                layout.text(quote);
            }
        }
        Attribute::Echo(echo) => php::echo(layout, *echo),
        Attribute::Comment(text) => layout.hugged(*text),
        Attribute::Directive(directive) => block::directive(layout, *directive),
        Attribute::Php(island) => php::island(layout, *island),
    }
}
