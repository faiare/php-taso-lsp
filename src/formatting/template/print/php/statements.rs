//! 複数行の文。並べ方は、PHP のファイルと同じ。

use mago_allocator::LocalArena;
use mago_formatter::settings::FormatSettings;
use mago_syntax::token::TokenKind as T;

use crate::formatting::template::layout::Line;
use crate::formatting::template::tokens::{
    Program, Token, is_parenthesis, is_same_program, tokens,
};
use crate::formatting::{Options, PASSES, Style, arranged, copies_too_much, settings};
use crate::parse::parse;

const OPEN: &str = "<?php\n\n";

/// 整形した `body`。読めないか、整形すると字句が変わるなら `None`。
pub fn format(body: &str, style: Style) -> Option<Vec<Line>> {
    if body.is_empty() {
        return None;
    }
    let mut code = prepared(body, style)?;
    // 最後の `;` は省ける。
    let is_open = !is_whole(&code);
    if is_open {
        code.push(';');
        if !is_whole(&code) {
            return None;
        }
    }
    // ヒアドキュメントは、字下げも含めて書かれたまま残す。
    let written = tokens(&code)?.into_iter();
    let documents: Vec<String> = written
        .filter(|token| matches!(token.kind, T::DocumentStart(_)))
        .map(|token| token.text.to_owned())
        .collect();
    let shared = settings(Options {
        style,
        tab_width: 4,
        uses_tabs: false,
    });
    let settings = FormatSettings {
        preserve_redundant_logical_binary_expression_parentheses: true,
        ..shared
    };
    let mut output = code.clone();
    for _ in 0..PASSES {
        // 括弧を外したまま繰り返すと、戻した後の形で落ち着かない。
        let once = parenthesized(&output, &arranged(&output, settings)?)?;
        if once == output {
            break;
        }
        output = once;
    }
    let output = finished(&output, &documents)?;
    let mut inside = output.trim_end().strip_prefix("<?php")?;
    if is_open {
        inside = inside.strip_suffix(';')?;
    }
    let inside = inside.trim_start_matches('\n');
    is_same_program(body, inside).then(|| lines(inside))?
}

/// 誤りがなく、整形しても遅くならないか。
fn is_whole(code: &str) -> bool {
    let arena = LocalArena::new();
    let program = parse(&arena, code.as_bytes());
    !program.has_errors() && !copies_too_much(program)
}

/// `mago-formatter` の扱わない書き換えをした、PHP のファイル。
///
/// Pint では、`use \A;` の先頭の `\` を除き、変数も `\` も読まないヒアドキュメントを `<<<'A'` にする。
fn prepared(body: &str, style: Style) -> Option<String> {
    let code = format!("{OPEN}{body}");
    let tokens = tokens(&code)?;
    let mut prepared = String::with_capacity(code.len());
    let mut copied = 0;
    let mut depth = 0_usize;
    for (at, token) in tokens.iter().enumerate() {
        match token.kind {
            T::CloseTag | T::InlineText => return None,
            T::LeftBrace => depth += 1,
            T::RightBrace => depth = depth.saturating_sub(1),
            T::FullyQualifiedIdentifier
                if style == Style::Pint
                    && depth == 0
                    && at > 0
                    && tokens[at - 1].kind == T::Use =>
            {
                prepared.push_str(&code[copied..token.start]);
                copied = token.start + 1;
            }
            T::DocumentStart(_) if style == Style::Pint && !token.text.contains(['$', '\\']) => {
                let label = token.text["<<<".len()..].lines().next()?.trim();
                if !label.starts_with('\'') {
                    prepared.push_str(&code[copied..token.start]);
                    prepared.push_str("<<<'");
                    prepared.push_str(label.trim_matches('"'));
                    prepared.push('\'');
                    copied = token.start + token.text.find('\n')?;
                }
            }
            _ => {}
        }
    }
    prepared.push_str(&code[copied..]);
    Some(prepared)
}

/// `mago-formatter` の出力に、設定にない書き方を当てる。
///
/// ヒアドキュメントを書かれたものに戻し、匿名クラスの `{` を、ほかのクラスと同じに次の行に置く。
fn finished(output: &str, documents: &[String]) -> Option<String> {
    let tokens = tokens(output)?;
    let mut documents = documents.iter();
    let mut finished = String::with_capacity(output.len());
    let mut copied = 0;
    // 名前のないクラスの `class` の位置。
    let mut class = None;
    for (at, token) in tokens.iter().enumerate() {
        match token.kind {
            T::DocumentStart(_) => {
                finished.push_str(&output[copied..token.start]);
                finished.push_str(documents.next()?);
                copied = token.end();
            }
            T::Class if is_anonymous(&tokens[..at]) => class = Some(token.start),
            T::LeftBrace => {
                let Some(class) = class.take() else {
                    continue;
                };
                let is_empty = tokens.get(at + 1)?.kind == T::RightBrace;
                let before = tokens[at - 1].end();
                if is_empty || output[class..token.start].contains('\n') {
                    continue;
                }
                let line = output[..class].rfind('\n').map_or(0, |newline| newline + 1);
                let indent = output[line..].len() - output[line..].trim_start_matches(' ').len();
                finished.push_str(&output[copied..before]);
                finished.push('\n');
                finished.push_str(&output[line..line + indent]);
                copied = token.start;
            }
            _ => {}
        }
    }
    finished.push_str(&output[copied..]);
    Some(finished)
}

/// `output` の括弧を、`code` に書かれたとおりに戻す。`mago-formatter` は、要らない括弧を除き、読みやすくする
/// 括弧を足す。
fn parenthesized(code: &str, output: &str) -> Option<String> {
    let written = Program::of(tokens(code)?).tokens;
    let printed = Program::of(tokens(output)?).tokens;
    let mut result = String::with_capacity(output.len());
    let (mut copied, mut end) = (0, 0);
    let mut printed = printed.iter().peekable();
    for token in &written {
        if !is_parenthesis(token.kind) {
            while let Some(added) = printed.next_if(|next| is_parenthesis(next.kind)) {
                result.push_str(&output[copied..added.start]);
                copied = added.end();
            }
        }
        if let Some(same) = printed.next_if(|next| next.is_same(token)) {
            end = same.end();
            continue;
        }
        let at = match token.kind {
            T::LeftParenthesis => printed.peek()?.start,
            T::RightParenthesis => end,
            _ => return None,
        };
        if at > copied {
            result.push_str(&output[copied..at]);
            copied = at;
        }
        result.push_str(token.text);
    }
    result.push_str(&output[copied..]);
    Some(result)
}

/// 次の `class` が `new class` か。間には修飾子がある。
fn is_anonymous(before: &[Token]) -> bool {
    let mut before = before.iter().rev();
    before
        .find(|token| !matches!(token.kind, T::Readonly | T::Final))
        .is_some_and(|token| token.kind == T::New)
}

/// 行に分ける。文字列とコメントの途中の行は、前の行に続ける。
fn lines(code: &str) -> Option<Vec<Line>> {
    let code = format!("{OPEN}{code}");
    // 字下げを変えない範囲。`*` を揃えたコメントは、普通の行とみなす。
    let kept: Vec<_> = tokens(&code)?
        .iter()
        .filter(|token| token.text.contains('\n'))
        .filter(|token| {
            let mut after = token.text.lines().skip(1);
            !token.kind.is_comment() || !after.all(|line| line.trim_start().starts_with('*'))
        })
        .map(|token| token.start..token.end())
        .collect();
    let mut kept = kept.iter().peekable();
    let mut lines: Vec<Line> = Vec::new();
    let mut at = OPEN.len();
    for line in code[OPEN.len()..].split('\n') {
        while kept.next_if(|range| range.end <= at).is_some() {}
        if let Some(last) = lines.last_mut()
            && kept.peek().is_some_and(|range| range.start < at)
        {
            last.text.push('\n');
            last.text.push_str(line);
        } else {
            let spaces = line.len() - line.trim_start_matches(' ').len();
            let level = spaces / 4;
            lines.push(Line {
                level,
                text: line[level * 4..].to_owned(),
            });
        }
        at += line.len() + 1;
    }
    Some(lines)
}
