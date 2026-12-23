//! サンプルに書いた正解を読む。書き方は `fixtures/README.md`。

/// サンプルの名前と、正解を読むディレクトリ。名前は、フレームワークの知識が要る印にも使う。
pub const SAMPLES: [(&str, &[&str]); 2] = [
    ("laravel", &["app", "bootstrap", "database", "routes"]),
    ("symfony", &["config", "src"]),
];

pub struct Annotation<'a> {
    pub line: usize,
    /// 指している名前の位置。
    pub start: usize,
    pub kind: &'a str,
    /// フレームワークの知識が要る。
    pub framework: bool,
    pub value: &'a str,
}

pub fn annotations<'a>(source: &'a str, sample: &str) -> Vec<Annotation<'a>> {
    let mut found = Vec::new();
    let (mut offset, mut code) = (0, 0);
    for (index, line) in source.split('\n').enumerate() {
        let start = offset;
        offset += line.len() + 1;
        let trimmed = line.trim_start();
        let Some(comment) = trimmed.strip_prefix("//") else {
            code = start;
            continue;
        };
        let indent = line.len() - trimmed.len();
        let marked = comment.trim_start();
        let (column, text) = if let Some(text) = marked.strip_prefix("<- ") {
            (indent, text)
        } else if marked.starts_with('^') {
            (
                line.len() - marked.len(),
                marked.trim_start_matches('^').trim_start(),
            )
        } else {
            continue;
        };
        let (kind, value) = text.split_once(": ").unwrap_or((text, ""));
        let (kind, framework) = match kind.split_once('(') {
            Some((kind, tag)) => {
                assert_eq!(tag.strip_suffix(')'), Some(sample), "{line}");
                (kind, true)
            }
            None => (kind, false),
        };
        found.push(Annotation {
            line: index + 1,
            start: code + column,
            kind,
            framework,
            value,
        });
    }
    found
}
