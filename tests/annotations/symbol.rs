//! サンプルの正解に書いた記号を読む。

use php_taso_lsp::index::Index;
use php_taso_lsp::infer::Symbol;

pub fn method(class: &str, name: &str) -> Symbol {
    Symbol::Method {
        class: class.into(),
        name: name.into(),
    }
}

pub fn property(class: &str, name: &str) -> Symbol {
    Symbol::Property {
        class: class.into(),
        name: name.into(),
    }
}

pub fn constant(class: &str, name: &str) -> Symbol {
    Symbol::Constant {
        class: class.into(),
        name: name.into(),
    }
}

/// サンプルの正解に書いた、変数でない記号。
pub fn parse_symbol(index: &Index, text: &str) -> Symbol {
    match text.split_once("::") {
        Some((class, name)) => match name.strip_prefix('$') {
            Some(name) => property(class, name),
            None if index.constant(class, name).is_some() => constant(class, name),
            None => method(class, name),
        },
        None if index.class(text).is_some() => Symbol::Class(text.into()),
        None if index.constants(text).next().is_some() => Symbol::GlobalConstant(text.into()),
        None => Symbol::Function(text.into()),
    }
}
