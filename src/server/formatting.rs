//! 整形への答え。編集は [`crate::formatting`] が作る。

use std::borrow::Cow;
use std::path::{Component, Path};

use lsp_types::{FormattingOptions, Range, TextEdit};
use serde_json::{Value, json};
use taso_lsp_base::position::Positions;

use super::php_files;
use super::query::{Client, Snapshot, is_replaced};
use crate::formatting::template::is_left_alone;
use crate::formatting::{Options, Style, format, format_blade};
use crate::keys::App;
use crate::parse::{Syntax, TextRange};

/// Laravel の本体にだけあるクラス。
const APPLICATION: &str = "Illuminate\\Foundation\\Application";

/// ファイル `path` を整形する編集。`range` があれば、その中だけ。整形しないか、片側だけの文字を書くことになれば `null`。
pub fn edits(
    snapshot: &Snapshot,
    path: &Path,
    range: Option<Range>,
    asked: &FormattingOptions,
    client: Client,
) -> Value {
    let is_blade = Syntax::of(path).is_blade();
    if php_files::contains(path) || is_blade && is_left_alone(path) {
        return Value::Null;
    }
    let source = snapshot.source(path);
    let Some(text) = source.as_deref().and_then(|text| str::from_utf8(text).ok()) else {
        return Value::Null;
    };
    let range = range.map(|range| {
        let start = client.encoding.offset(text, range.start);
        let end = client.encoding.offset(text, range.end);
        TextRange::at(start, end.saturating_sub(start))
    });
    let options = Options {
        style: style(snapshot, path),
        tab_width: usize::try_from(asked.tab_size).unwrap_or(usize::MAX),
        uses_tabs: !asked.insert_spaces,
    };
    let edits = if is_blade {
        format_blade(text, range, options)
    } else {
        format(text, range, options)
    };
    let Some(edits) = edits else {
        return Value::Null;
    };
    // 書く文字は、この文書から来たものだけ。
    let has_halves = snapshot.has_halves(path);
    if has_halves && edits.iter().any(|edit| is_replaced(&edit.text)) {
        return Value::Null;
    }
    let offsets = edits
        .iter()
        .flat_map(|edit| [edit.range.start as usize, edit.range.end as usize]);
    let positions = Positions::new(client.encoding, text.as_bytes(), offsets);
    let edits = edits.into_iter().map(|edit| TextEdit {
        range: positions.range(edit.range.bytes()),
        new_text: edit.text,
    });
    json!(edits.collect::<Vec<_>>())
}

/// Laravel のプロジェクトでは Pint、ほかは PER-CS。
fn style(snapshot: &Snapshot, path: &Path) -> Style {
    let index = &snapshot.index;
    let read = |path: &Path| snapshot.source(path).map(Cow::into_owned);
    let mut frameworks = index.classes(APPLICATION).filter_map(|(file, _)| file);
    // 依存を入れていないアプリは、形で見分ける。
    let uses_laravel = App::of(path, index, &read).is_some()
        || frameworks.any(|file| {
            // 保存していない文書は、どのプロジェクトのものか分からない。
            path.is_relative() || root(snapshot, file).is_some_and(|root| path.starts_with(root))
        });
    if uses_laravel {
        Style::Pint
    } else {
        Style::Per
    }
}

/// ファイル `file` を依存として入れているディレクトリ。依存でなければ、作業フォルダー。
fn root<'a>(snapshot: &'a Snapshot, file: &'a Path) -> Option<&'a Path> {
    let vendor = Component::Normal("vendor".as_ref());
    let above = file.ancestors();
    let installed = above
        .filter(|directory| directory.components().next_back() == Some(vendor))
        .last();
    match installed {
        Some(vendor) => vendor.parent(),
        None => snapshot.folders.split(file).map(|(folder, _)| folder),
    }
}
