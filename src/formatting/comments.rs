//! 整形の前と後の、コメントの対応。
//!
//! `mago-formatter` は、行末のコメントが続くと順を入れ替えることがあり、`*` のない複数行のコメントには
//! `*` を足して、中の字下げを消す。

use std::collections::HashMap;
use std::ops::Range;

use mago_syntax::cst::{Program, TriviaSequenceExt};

/// コメントの中身。書き方（`#` と `//`、`*` の有無、空白）の違いは含まない。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Content {
    is_docblock: bool,
    lines: Vec<String>,
}

impl Content {
    pub fn of(text: &str) -> Self {
        let is_mark = |c: char| c.is_whitespace() || "*/#".contains(c);
        let lines = text.lines().map(|line| line.trim_matches(is_mark));
        let lines = lines.filter(|line| !line.is_empty());
        Self {
            is_docblock: text.starts_with("/**"),
            lines: lines.map(str::to_owned).collect(),
        }
    }
}

/// `text` の中の、前から順のコメント。
pub fn comments(text: &str, program: &Program) -> Vec<(Range<usize>, Content)> {
    let comments = program.trivia.comments().map(|comment| {
        let range = comment.span.start.offset as usize..comment.span.end.offset as usize;
        (range.clone(), Content::of(&text[range]))
    });
    comments.collect()
}

/// `output` のうち、`*` を揃えていない複数行のコメントを、`source` に書かれたとおりに戻したもの。
pub fn restored(
    (source, program): (&str, &Program),
    (output, formatted): (&str, &Program),
) -> String {
    let written: HashMap<Content, String> = comments(source, program)
        .into_iter()
        .map(|(range, content)| (content, &source[range]))
        .filter(|(_, text)| is_free(text))
        .map(|(content, text)| (content, text.replace("\r\n", "\n")))
        .collect();
    if written.is_empty() {
        return output.to_owned();
    }
    let mut result = String::with_capacity(output.len());
    let mut copied = 0;
    for (range, content) in comments(output, formatted) {
        if let Some(text) = written.get(&content) {
            result.push_str(&output[copied..range.start]);
            result.push_str(text);
            copied = range.end;
        }
    }
    result.push_str(&output[copied..]);
    result
}

/// 2 行目からの行に、`*` で始まらないものがあるか。
fn is_free(comment: &str) -> bool {
    let mut lines = comment.lines().skip(1).map(str::trim_start);
    comment.starts_with("/*") && lines.any(|line| !line.is_empty() && !line.starts_with('*'))
}
