//! コメント。

use crate::formatting::template::layout::Layout;
use crate::formatting::template::tree::Comment;

/// 複数行のものは、中の相対的な字下げを保って、全体を動かす。最も浅い行（多くは終わりの記号）を始まりに揃える。
pub fn comment<'a>(layout: &mut Layout<'a>, comment: Comment<'a>) {
    if let Some((open, body, close)) = conditional(comment.text) {
        layout.group(|layout| {
            layout.text(open);
            layout.indent(|layout| {
                layout.line();
                layout.text(body);
            });
            layout.line();
            layout.text(close);
        });
        return;
    }
    let last = comment.text.rsplit('\n').next().unwrap_or_default();
    // 終わりの記号の前に文があれば、その行は、始まりの行に対して字下げされている。
    let has_text = !matches!(last.trim(), "--}}" | "-->");
    layout.shifted(comment.text, has_text.then_some(comment.indent));
}

/// 中身が 1 行だけの `<!--[if IE]> … <![endif]-->` の、始まりと中身と終わり。
fn conditional(text: &str) -> Option<(&str, &str, &str)> {
    const CLOSE: &str = "<![endif]-->";
    let inside = text.strip_suffix(CLOSE)?;
    let open = inside.starts_with("<!--[if").then(|| inside.find("]>"))?? + 2;
    let (open, written) = inside.split_at(open);
    let body = written.trim();
    let has_spaces =
        written.starts_with(char::is_whitespace) && written.ends_with(char::is_whitespace);
    let is_one_line = has_spaces && !body.is_empty() && !body.contains('\n');
    is_one_line.then_some((open, body, CLOSE))
}
