//! 整形。並べ方は `mago-formatter` が決め、ここでは、返してよい編集だけを選ぶ。
//!
//! どちらの整形も、ファイル全体を 1 度整形する。範囲の整形では、範囲に収まる文とメンバーを、整形した側の
//! 同じものと置き換える。編集は、元と違う行だけにする。

mod comments;
mod lines;
mod selection;
pub mod template;

use mago_allocator::LocalArena;
use mago_database::file::File;
use mago_formatter::Formatter;
use mago_formatter::presets::FormatterPreset;
use mago_formatter::settings::{EndOfLine, FormatSettings};
use mago_php_version::PHPVersion;
use mago_syntax::cst::{Node, Program};

use crate::parse::{TextRange, parse};
use comments::restored;
use lines::Newlines;
use selection::Side;

/// 字下げの幅の上限。大きな値を頼まれても、メモリを使い切らない。
const MAX_TAB_WIDTH: usize = 16;

/// 整形するソースの長さの上限。途中のデータに、普通のコードで約 600 倍、`function f($a,$a,…)` で約 2,000 倍の
/// メモリを使う。
const MAX_SIZE: usize = 512 * 1024;

/// 整形を繰り返す回数。
const PASSES: usize = 2;

/// 先頭の引数の中に、先頭の引数があり、と続く深さの上限。
const MAX_COPIED: usize = 8;

/// 書き方の決まり。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    /// PER-CS。
    Per,
    /// Laravel の Pint の既定。
    Pint,
}

/// 頼まれた書き方。
#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub style: Style,
    pub tab_width: usize,
    pub uses_tabs: bool,
}

/// `range` を `text` に置き換えること。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    pub range: TextRange,
    pub text: String,
}

/// PHP の `source` を整形する編集。前から順に並び、重ならない。`range` があれば、その外を変えない。
///
/// 構文の誤りがあるか、整形すると壊れるか、大きすぎるなら `None`。
#[must_use]
pub fn format(source: &str, range: Option<TextRange>, options: Options) -> Option<Vec<Edit>> {
    if source.len() > MAX_SIZE {
        return None;
    }
    let newlines = Newlines::of(source)?;
    let arena = LocalArena::new();
    let program = parse(&arena, source.as_bytes());
    if program.has_errors() || copies_too_much(program) {
        return None;
    }
    let settings = settings(options);
    // 行末のコメントの前後などは、2 度目で落ち着く。
    let mut output = source.to_owned();
    for _ in 0..PASSES {
        let once = arranged(&output, settings)?;
        if once == output {
            break;
        }
        output = once;
    }
    let formatted = parse(&arena, output.as_bytes());
    let (before, after) = (Side::new(source, program), Side::new(&output, formatted));
    let whole = TextRange::at(0, source.len());
    let range = range.unwrap_or(whole);
    let keeps_comments = before
        .contents(&(0..source.len()))
        .eq(after.contents(&(0..output.len())));
    let edits = if range == whole && keeps_comments {
        newlines.edits(source, 0, &output)
    } else {
        let replaced = selection::replaced(&before, &after, range).into_iter();
        let edits = replaced.flat_map(|(before, after)| {
            newlines.edits(&source[before.clone()], before.start, &output[after])
        });
        edits.collect()
    };
    let is_sound = edits.is_empty() || {
        let edited = apply(source, &edits);
        !parse(&arena, edited.as_bytes()).has_errors()
    };
    is_sound.then_some(edits)
}

/// Blade の `source` を整形する編集。読めないか、整形すると意味が変わるか、大きすぎるなら `None`。
#[must_use]
pub fn format_blade(source: &str, options: Options) -> Option<Vec<Edit>> {
    if source.len() > MAX_SIZE {
        return None;
    }
    let newlines = Newlines::of(source)?;
    let tab_width = options.tab_width.clamp(1, MAX_TAB_WIDTH);
    let output = template::format(source, true, tab_width, options.uses_tabs)?;
    Some(newlines.edits(source, 0, &output))
}

/// 並べ直した `source`。改行は `\n`。
fn arranged(source: &str, settings: FormatSettings) -> Option<String> {
    let arena = LocalArena::new();
    let program = parse(&arena, source.as_bytes());
    let output = printed(&arena, source, program, settings)?;
    let formatted = parse(&arena, output.as_bytes());
    (!formatted.has_errors()).then(|| restored((source, program), (output, formatted)))
}

/// `mago-formatter` の出力そのもの。
fn printed<'a>(
    arena: &'a LocalArena,
    source: &str,
    program: &'a Program<'a>,
    settings: FormatSettings,
) -> Option<&'a str> {
    let file = File::ephemeral(b"".into(), source.as_bytes().to_vec().into());
    // `(new A)->b()` の括弧を外すと、8.3 までの PHP では動かない。版が関わるのは、ここだけ。
    let formatter = Formatter::new(arena, PHPVersion::PHP83, settings);
    str::from_utf8(formatter.format(&file, program)).ok()
}

/// 整形に、とても長い時間とメモリがかかるか。
///
/// `mago-formatter` は、2 つ以上の引数の先頭と、属性の引数を何度も複製するので、入れ子の深さに対して
/// 指数的に増える。
fn copies_too_much(program: &Program) -> bool {
    let mut rest = vec![(Node::Program(program), 0)];
    while let Some((node, depth)) = rest.pop() {
        if depth > MAX_COPIED {
            return true;
        }
        let is_list = matches!(node, Node::ArgumentList(_) | Node::PartialArgumentList(_));
        let mut is_first = is_list;
        let children = rest.len();
        node.visit_children(|child| {
            let is_copied = is_first || matches!(node, Node::Attribute(_));
            is_first = false;
            rest.push((child, depth + usize::from(is_copied)));
        });
        if is_list && rest.len() == children + 1 {
            rest[children].1 = depth;
        }
    }
    false
}

/// 前から順に並ぶ `edits` を当てた `source`。
#[must_use]
pub fn apply(source: &str, edits: &[Edit]) -> String {
    let mut edited = String::with_capacity(source.len());
    let mut copied = 0;
    for Edit { range, text } in edits {
        edited.push_str(&source[copied..range.start as usize]);
        edited.push_str(text);
        copied = range.end as usize;
    }
    edited.push_str(&source[copied..]);
    edited
}

fn settings(options: Options) -> FormatSettings {
    let settings = match options.style {
        Style::Per => FormatterPreset::Default.settings(),
        // Pint は長い行を折り返さない。Pint 済みの Laravel（27.5 万行）を整形して、変わる行が最も少ない値に
        // した。元の設定では 2.75% が変わり、これでは 2.52%。
        Style::Pint => FormatSettings {
            print_width: 160,
            break_promoted_properties_list: false,
            parameter_attribute_on_new_line: false,
            ..FormatterPreset::Pint.settings()
        },
    };
    FormatSettings {
        tab_width: options.tab_width.clamp(1, MAX_TAB_WIDTH),
        use_tabs: options.uses_tabs,
        // 元の改行には、編集にするときに合わせる。
        end_of_line: EndOfLine::Lf,
        ..settings
    }
}
