//! アウトラインとシンボルの検索への答え。宣言は [`crate::symbols`] が集める。

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use lsp_types::{DocumentSymbol, Location, OneOf, SymbolKind, WorkspaceSymbol};
use mago_allocator::LocalArena;
use rayon::prelude::*;
use serde_json::{Value, json};
use taso_lsp_base::position::Positions;

use super::query::{Client, Snapshot};
use crate::parse::{Syntax, TextRange};
use crate::symbols::Kind;
use crate::symbols::outline::{Item, outline};
use crate::symbols::search::{Declared, locate, select};

/// ファイル `path` の宣言。読めなければ空。
pub fn document(snapshot: &Snapshot, path: &Path, client: Client) -> Value {
    let (Some(source), Some(uri)) = (snapshot.source(path), snapshot.uri(path)) else {
        return json!([]);
    };
    let arena = LocalArena::new();
    let items = outline(Syntax::of(path).parse(&arena, &source));
    let mut offsets = Vec::new();
    collect_offsets(&items, &mut offsets);
    let positions = Positions::new(client.encoding, &source, offsets);
    if client.nests_symbols {
        json!(nested(items, &positions, client.knows_enum_members))
    } else {
        let at = |range: TextRange| Location {
            uri: uri.clone(),
            range: positions.range(range.bytes()),
        };
        let mut found = Vec::new();
        flatten(items, None, &mut |item, container| {
            let kind = kind(item.kind, client.knows_enum_members);
            found.push(information(
                item.name.clone(),
                kind,
                container,
                at(item.range),
            ));
        });
        json!(found)
    }
}

fn collect_offsets(items: &[Item], offsets: &mut Vec<usize>) {
    for item in items {
        for range in [item.range, item.name_range] {
            offsets.extend([range.start as usize, range.end as usize]);
        }
        collect_offsets(&item.children, offsets);
    }
}

fn nested(
    items: Vec<Item>,
    positions: &Positions,
    knows_enum_members: bool,
) -> Vec<DocumentSymbol> {
    let items = items.into_iter().map(|item| {
        let children = nested(item.children, positions, knows_enum_members);
        #[expect(deprecated, reason = "使わない項目も書かないと作れない")]
        DocumentSymbol {
            name: item.name,
            detail: None,
            kind: kind(item.kind, knows_enum_members),
            tags: None,
            deprecated: None,
            range: positions.range(item.range.bytes()),
            selection_range: positions.range(item.name_range.bytes()),
            children: (!children.is_empty()).then_some(children),
        }
    });
    items.collect()
}

/// 外側のものから順に、すぐ外側の宣言の名前とあわせて渡す。
fn flatten(items: Vec<Item>, container: Option<&str>, found: &mut dyn FnMut(&Item, Option<&str>)) {
    for mut item in items {
        let children = std::mem::take(&mut item.children);
        found(&item, container);
        flatten(children, Some(&item.name), found);
    }
}

/// 範囲のある `WorkspaceSymbol` は、前からある `SymbolInformation` と同じ形になる。
fn information(
    name: String,
    kind: SymbolKind,
    container: Option<&str>,
    location: Location,
) -> WorkspaceSymbol {
    WorkspaceSymbol {
        name,
        kind,
        tags: None,
        container_name: container.map(str::to_owned),
        location: OneOf::Left(location),
        data: None,
    }
}

/// プロジェクト全体の、`query` に合う宣言。取り消したら `None`。
pub fn search(
    snapshot: &Snapshot,
    client: Client,
    read: &(dyn Fn(&Path) -> Option<Vec<u8>> + Sync),
    cancelled: &AtomicBool,
    query: &str,
) -> Option<Value> {
    let selected = select(&snapshot.project(read, cancelled), query).ok()?;
    let mut files: HashMap<&Path, Vec<(usize, Declared)>> = HashMap::new();
    for (order, (path, declared)) in selected.into_iter().enumerate() {
        files.entry(path).or_default().push((order, declared));
    }
    let found: Option<Vec<_>> = files
        .into_par_iter()
        .map(|(path, wanted)| {
            let proceed = !cancelled.load(Ordering::Relaxed);
            proceed.then(|| in_file(snapshot, client, path, &wanted))
        })
        .collect();
    let mut found: Vec<_> = found?.into_iter().flatten().collect();
    found.sort_unstable_by_key(|(order, _)| *order);
    let found: Vec<WorkspaceSymbol> = found.into_iter().map(|(_, symbol)| symbol).collect();
    Some(json!(found))
}

/// `wanted` のうち、いまの内容にあるもの。
fn in_file(
    snapshot: &Snapshot,
    client: Client,
    path: &Path,
    wanted: &[(usize, Declared)],
) -> Vec<(usize, WorkspaceSymbol)> {
    let (Some(source), Some(uri)) = (snapshot.source(path), snapshot.uri(path)) else {
        return Vec::new();
    };
    let arena = LocalArena::new();
    let program = Syntax::of(path).parse(&arena, &source);
    let names: Vec<Declared> = wanted.iter().map(|(_, declared)| *declared).collect();
    let ranges = locate(program, &names);
    let offsets = ranges.iter().flatten();
    let offsets = offsets.flat_map(|range| [range.start as usize, range.end as usize]);
    let positions = Positions::new(client.encoding, &source, offsets);
    let found = wanted
        .iter()
        .zip(ranges)
        .filter_map(|((order, declared), range)| {
            let sigil = if declared.kind == Kind::Property {
                "$"
            } else {
                ""
            };
            let container = Some(declared.container).filter(|container| !container.is_empty());
            let location = Location {
                uri: uri.clone(),
                range: positions.range(range?.bytes()),
            };
            let kind = kind(declared.kind, client.finds_enum_members);
            let name = format!("{sigil}{}", declared.name);
            Some((*order, information(name, kind, container, location)))
        });
    found.collect()
}

/// `knows_enum_members` は、`Array` より後に加わった種類を、相手が知っているか。
fn kind(kind: Kind, knows_enum_members: bool) -> SymbolKind {
    match kind {
        Kind::Namespace => SymbolKind::NAMESPACE,
        // トレイトの種類は、仕様にない。
        Kind::Class | Kind::Trait => SymbolKind::CLASS,
        Kind::Interface => SymbolKind::INTERFACE,
        Kind::Enum => SymbolKind::ENUM,
        Kind::Function => SymbolKind::FUNCTION,
        Kind::Constructor => SymbolKind::CONSTRUCTOR,
        Kind::Method => SymbolKind::METHOD,
        Kind::Property => SymbolKind::PROPERTY,
        Kind::Case if knows_enum_members => SymbolKind::ENUM_MEMBER,
        Kind::Constant | Kind::Case => SymbolKind::CONSTANT,
    }
}
