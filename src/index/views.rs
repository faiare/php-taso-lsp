//! テンプレートと、それに値を渡すファイルの表。

use foldhash::HashMap;
use mago_database::file::FileId;

use super::{FileSummary, Index};
use crate::framework::views::Renderer;

#[derive(Clone, Debug, Default)]
pub(super) struct Views(HashMap<FileId, Vec<usize>>);

impl Views {
    pub(super) fn add(&mut self, file: usize, summary: &FileSummary) {
        for view in renderer(summary).into_iter().flat_map(|found| &found.views) {
            self.0.entry(*view).or_default().push(file);
        }
    }

    pub(super) fn forget(&mut self, file: usize, summary: &FileSummary) {
        for view in renderer(summary).into_iter().flat_map(|found| &found.views) {
            if let Some(files) = self.0.get_mut(view) {
                files.retain(|other| *other != file);
            }
        }
    }
}

fn renderer(summary: &FileSummary) -> Option<&Renderer> {
    summary.framework.as_ref()?.renderer.as_ref()
}

impl Index {
    /// `view` に値を渡すファイル。
    pub(crate) fn renderers(&self, view: FileId) -> impl Iterator<Item = &Renderer> {
        let files = self.views.0.get(&view).into_iter().flatten();
        files.filter_map(|file| renderer(&self.files[*file].as_ref()?.1))
    }
}
