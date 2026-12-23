//! 新しい名前が、PHP の名前として正しいか。

use crate::index::is_word_byte;
use crate::infer::Symbol;

/// クラス・関数・クラスの外の定数の名前にできない語。
const KEYWORDS: &str = "abstract and array as break callable case catch class clone const continue \
    declare default die do echo else elseif empty enddeclare endfor endforeach endif endswitch \
    endwhile eval exit extends final finally fn for foreach function global goto if implements \
    include include_once instanceof insteadof interface isset list match namespace new or print \
    private protected public readonly require require_once return static switch throw trait try \
    unset use var while xor yield __halt_compiler __class__ __dir__ __file__ __function__ __line__ \
    __method__ __namespace__ __property__ __trait__";

/// ほかに、クラスの名前にできない語。
const TYPES: &str = "bool false float int iterable mixed never null object parent self string true \
    void";

/// 代入しなくても、PHP が値を入れる変数。
const PREDEFINED: &str = "this GLOBALS _COOKIE _ENV _FILES _GET _POST _REQUEST _SERVER _SESSION";

pub(super) fn is_valid(symbol: &Symbol, name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let within = |words: &str| words.split(' ').any(|word| word == lower);
    is_word(name)
        && match symbol {
            Symbol::Class(_) => !within(KEYWORDS) && !within(TYPES),
            Symbol::Function(_) => !within(KEYWORDS),
            Symbol::GlobalConstant(_) => !within(KEYWORDS) && !within("true false null"),
            Symbol::Method { .. } => !is_magic(name),
            Symbol::Property { .. } => true,
            // `Foo::class` は、クラスの名前になる。
            Symbol::Constant { .. } => lower != "class",
            Symbol::Variable(_) => !is_predefined(name),
        }
}

/// 名前の形をした、1 つの語か。
pub(super) fn is_word(name: &str) -> bool {
    let bytes = name.as_bytes();
    bytes.first().is_some_and(|first| !first.is_ascii_digit())
        && bytes.iter().all(|byte| is_word_byte(*byte))
}

/// PHP が決まった名前で呼ぶメソッド。
pub(super) fn is_magic(method: &str) -> bool {
    method.starts_with("__")
}

pub(super) fn is_predefined(variable: &str) -> bool {
    PREDEFINED.split(' ').any(|name| name == variable)
}
