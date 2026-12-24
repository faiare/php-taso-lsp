//! PHP の断片。

use crate::formatting::template::layout::Layout;
use crate::formatting::template::tree::{Echo, Island};

pub fn echo<'a>(layout: &mut Layout<'a>, echo: Echo<'a>) {
    layout.text(echo.open);
    let body = echo.body.trim();
    if !body.is_empty() {
        layout.text(" ");
        layout.verbatim(body);
        // `<?= $a // 説明 ?>` の後ろには、空白があってもよい。
        layout.text(" ");
    }
    layout.text(echo.close);
}

/// ディレクティブの引数。括弧は含まない。
pub fn arguments<'a>(layout: &mut Layout<'a>, arguments: &'a str) {
    layout.hugged(arguments.trim());
}

/// `<?php … ?>`。
pub fn island<'a>(layout: &mut Layout<'a>, island: Island<'a>) {
    layout.text("<?php");
    if !island.is_closed {
        layout.verbatim(island.body.trim_end());
        return;
    }
    let body = island.body.trim();
    if body.contains('\n') {
        // 最初の行の改行も含めて、書かれたまま残す。
        layout.verbatim(island.body);
        layout.text("?>");
        return;
    }
    if !body.is_empty() {
        layout.text(" ");
        layout.text(body);
    }
    layout.text(" ?>");
}

/// `@php … @endphp`。
pub fn block<'a>(layout: &mut Layout<'a>, body: &'a str) {
    layout.text("@php");
    layout.verbatim(body);
    layout.text("@endphp");
}
