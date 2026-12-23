//! docblock が型でなく文として挙げる、クラスとメンバー（`@see Foo::bar()` など）。

use super::lexer::{Lexer, Token, is_word};

/// 後ろに、コードの中の名前を書くタグ。
const TAGS: [&str; 5] = ["see", "uses", "used-by", "link", "covers"];

/// 挙げられた名前。どれも書かれたままで、`$` と `()` は除く。
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Mention<'a> {
    /// `::` の左か、クラスだけの名前。`foo()` では `None`。
    pub class: Option<&'a str>,
    pub member: Option<&'a str>,
    /// メンバーの後ろに `()` がある。
    pub is_call: bool,
    /// メンバーの前に `$` がある。
    pub is_property: bool,
    /// タグのすぐ後ろに書かれている。文章の中の `Foo::bar` では `false`。
    pub is_tagged: bool,
}

/// タグの後ろの名前と、文章の中の `Foo::bar`。
pub(crate) fn mentions(docblock: &str) -> Vec<Mention<'_>> {
    let mut lexer = Lexer {
        source: docblock.strip_suffix("*/").unwrap_or(docblock),
        position: 0,
    };
    let mut found = Vec::new();
    loop {
        let start = lexer;
        match lexer.next() {
            Token::End => return found,
            Token::Symbol('@') => {
                let is_tag = matches!(lexer.peek(), Token::Label(tag) if TAGS.contains(&tag));
                if !is_tag {
                    continue;
                }
                lexer.next();
                if lexer.next() == Token::Space {
                    let before = lexer;
                    match reference(&mut lexer, true) {
                        Some(mention) => found.push(mention),
                        None => lexer = before,
                    }
                }
            }
            Token::Label(_) => {
                let mut ahead = start;
                if let Some(mention) = reference(&mut ahead, false)
                    && mention.class.is_some()
                    && mention.member.is_some()
                {
                    found.push(mention);
                    lexer = ahead;
                }
            }
            _ => {}
        }
    }
}

fn reference<'a>(lexer: &mut Lexer<'a>, is_tagged: bool) -> Option<Mention<'a>> {
    let mut mention = Mention {
        class: Some(name(lexer.next())?),
        member: None,
        is_call: false,
        is_property: false,
        is_tagged,
    };
    if lexer.peek() == Token::DoubleColon {
        lexer.next();
        mention.member = Some(match lexer.next() {
            Token::Variable(property) => {
                mention.is_property = true;
                &property[1..]
            }
            member => name(member)?,
        });
    }
    if lexer.rest().starts_with("()") {
        lexer.next();
        lexer.next();
        mention.is_call = true;
        if mention.member.is_none() {
            mention.member = mention.class.take();
        }
    }
    // URL やファイルの名前は、クラスの名前ではない。
    let mut rest = lexer.rest().chars();
    let ends = match rest.next() {
        Some(':' | '/' | '@' | '-') => false,
        Some('.') => rest.next().is_none_or(|next| !is_word(next)),
        _ => true,
    };
    ends.then_some(mention)
}

/// 名前として書ける字句なら、その名前。
fn name(token: Token<'_>) -> Option<&str> {
    match token {
        Token::Label(name) => (!name.contains(['-', '*']) && !name.ends_with('\\')).then_some(name),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 挙げられた名前。文章の中のものは `~` を付ける。
    fn found(docblock: &str) -> Vec<String> {
        let shown = mentions(docblock).into_iter().map(|mention| {
            let mark = if mention.is_tagged { "" } else { "~" };
            let class = mention.class.unwrap_or("-");
            let member = mention.member.map_or(String::new(), |member| {
                let dollar = if mention.is_property { "$" } else { "" };
                format!("::{dollar}{member}")
            });
            let call = if mention.is_call { "()" } else { "" };
            format!("{mark}{class}{member}{call}")
        });
        shown.collect()
    }

    #[test]
    fn tags_name_classes_and_members() {
        assert_eq!(
            found(
                "/** @see \\A\\Foo\n * @see Foo::bar() text\n * {@see Foo::$x}, @uses Foo::BAR.\n * @link go() */"
            ),
            ["\\A\\Foo", "Foo::bar()", "Foo::$x", "Foo::BAR", "-::go()"]
        );
        assert_eq!(found("/** calls Foo::bar() and Foo */"), ["~Foo::bar()"]);
    }

    #[test]
    fn addresses_and_files_are_not_names() {
        for text in [
            "/** @see https://example.com/a */",
            "/** @link example.com */",
            "/** @see src/Foo.php */",
            "/** @see Foo::BAR_* */",
            "/** @see */",
            "/** @see",
            "/** me@see.com */",
            "/** @see $this */",
        ] {
            assert_eq!(found(text), [] as [&str; 0], "{text}");
        }
    }
}
