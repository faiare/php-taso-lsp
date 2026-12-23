//! クラスを作る所に渡した値の表。

use foldhash::HashMap;

use super::{FileSummary, Index, Location, add, drop_file};
use crate::framework::passed::Passed;

/// 小文字にした完全な名前から、それを作る所。
#[derive(Clone, Debug, Default)]
pub(super) struct Makers(HashMap<Box<str>, Vec<Location>>);

impl Makers {
    pub(super) fn add(&mut self, file: usize, summary: &FileSummary) {
        for (position, passed) in passed(summary).iter().enumerate() {
            let made = passed.resource.to_ascii_lowercase();
            add(&mut self.0, made, Location { file, position });
        }
    }

    pub(super) fn forget(&mut self, file: usize, summary: &FileSummary) {
        for passed in passed(summary) {
            drop_file(&mut self.0, &passed.resource.to_ascii_lowercase(), file);
        }
    }
}

fn passed(summary: &FileSummary) -> &[Passed] {
    summary
        .framework
        .as_ref()
        .map_or(&[], |facts| &facts.passed)
}

impl Index {
    /// クラス `made` を作る所に渡した値のうち、型の分かるもの。
    pub(crate) fn passed_to(&self, made: &str) -> impl Iterator<Item = &Passed> {
        let places = self.locate(&self.makers.0, &made.to_ascii_lowercase());
        places.map(|(_, summary, at)| &passed(summary)[at])
    }
}
