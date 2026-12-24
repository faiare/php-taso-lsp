//! ずっと持ち続けるデータを、中身を変えずに小さくする。
//!
//! 項目ごとに何をするかは書かない。[`compact!`] に構造体の項目をすべて並べるだけで、並べ忘れと、
//! [`Compact`] のない型は、コンパイルエラーになる。

use std::hash::BuildHasher;
use std::sync::{Arc, Mutex, PoisonError};

use foldhash::HashSet;
use foldhash::fast::FixedState;

/// 余りの容量を手放し、同じ内容の文字列を 1 つにまとめる。
pub(crate) trait Compact {
    fn compact(&mut self, strings: &Strings);
}

/// 一緒に小さくするデータの間で、同じ内容の文字列を 1 つにするための表。
///
/// 使い終わったら捨てる。持ち続けると、使われなくなった文字列が溜まる。
#[derive(Default)]
pub(crate) struct Strings {
    /// 並列に使っても待たせないように、内容で分ける。
    shards: [Mutex<HashSet<Arc<str>>>; 32],
}

impl Strings {
    fn share(&self, string: &mut Arc<str>) {
        let hash = FixedState::default().hash_one(&**string);
        #[expect(clippy::cast_possible_truncation, reason = "表を選ぶだけ")]
        let shard = &self.shards[hash as usize % self.shards.len()];
        let mut known = shard.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(same) = known.get(string) {
            *string = same.clone();
        } else {
            known.insert(string.clone());
        }
    }
}

impl Compact for Arc<str> {
    fn compact(&mut self, strings: &Strings) {
        strings.share(self);
    }
}

impl<T: Compact> Compact for Vec<T> {
    fn compact(&mut self, strings: &Strings) {
        self.shrink_to_fit();
        for item in self {
            item.compact(strings);
        }
    }
}

impl<T: Compact> Compact for Arc<[T]> {
    fn compact(&mut self, strings: &Strings) {
        // ほかと共有しているものは、そのままにする。
        for item in Arc::get_mut(self).into_iter().flatten() {
            item.compact(strings);
        }
    }
}

impl<T: Compact> Compact for Option<T> {
    fn compact(&mut self, strings: &Strings) {
        if let Some(inner) = self {
            inner.compact(strings);
        }
    }
}

impl<T: Compact> Compact for Box<T> {
    fn compact(&mut self, strings: &Strings) {
        (**self).compact(strings);
    }
}

impl<A: Compact, B: Compact> Compact for (A, B) {
    fn compact(&mut self, strings: &Strings) {
        self.0.compact(strings);
        self.1.compact(strings);
    }
}

/// 構造体に [`Compact`] を付ける。項目は、小さくするものがなくても、すべて並べる。
///
/// 並べ忘れると「pattern requires `..`」のエラーになる。`..` は足さず、足りない項目を並べる。
macro_rules! compact {
    ($($name:ident { $($field:ident),* $(,)? })*) => {
        $(impl $crate::compact::Compact for $name {
            fn compact(&mut self, strings: &$crate::compact::Strings) {
                let Self { $($field),* } = self;
                $($crate::compact::Compact::compact($field, strings);)*
            }
        })*
    };
}

/// 小さくするものがない型。
macro_rules! already_compact {
    ($($name:ty),* $(,)?) => {
        $(impl $crate::compact::Compact for $name {
            fn compact(&mut self, _: &$crate::compact::Strings) {}
        })*
    };
}

pub(crate) use {already_compact, compact};

already_compact!(bool, u8);
