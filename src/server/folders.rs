//! 作業フォルダーを、相手の知らせてくる形から読む。

use std::path::PathBuf;

use lsp_types::{OneOf, WorkspaceFolder, WorkspaceFoldersServerCapabilities};
use serde_json::Value;

use super::uri;
use crate::folders::Folders;

/// `initialize` に書かれた作業フォルダー。なければ `rootUri`。
///
/// どちらもなければ、どこかを推測せず、開いたファイルだけを扱う。
pub fn initial(params: &Value) -> Folders {
    let path = |uri: &Value| uri::to_path(&uri.as_str()?.parse().ok()?);
    let folders = params["workspaceFolders"].as_array().into_iter().flatten();
    let folders = Folders::new(folders.filter_map(|folder| path(&folder["uri"])));
    if folders == Folders::default() {
        Folders::new(path(&params["rootUri"]))
    } else {
        folders
    }
}

/// ディスクにないものは除く。
pub fn paths(folders: &[WorkspaceFolder]) -> Vec<PathBuf> {
    let paths = folders.iter().map(|folder| uri::to_path(&folder.uri));
    paths.flatten().collect()
}

/// 足し引きを知らせてほしいこと。作業フォルダーを扱う相手（`is_supported`）だけに書く。
pub fn capabilities(is_supported: bool) -> Option<WorkspaceFoldersServerCapabilities> {
    is_supported.then_some(WorkspaceFoldersServerCapabilities {
        supported: Some(true),
        change_notifications: Some(OneOf::Left(true)),
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_folders_come_before_the_root_uri() {
        let folders = json!([
            {"uri": "file:///a", "name": "a"},
            {"uri": "vscode-vfs://b/c", "name": "b"},
            {"uri": "file:///b", "name": "b"},
        ]);
        let both = json!({"rootUri": "file:///c", "workspaceFolders": folders});
        assert_eq!(initial(&both), Folders::new(["/a", "/b"]));
        for folders in [json!(null), json!([])] {
            let params = json!({"rootUri": "file:///c", "workspaceFolders": folders});
            assert_eq!(initial(&params), Folders::new(["/c"]));
        }
        assert_eq!(initial(&json!({"rootUri": null})), Folders::default());
    }
}
