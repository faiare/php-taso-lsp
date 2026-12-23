//! Laravel の規則が効くところ。索引はサンプルのもの。

use std::path::Path;

use mago_allocator::LocalArena;
use php_taso_lsp::completion::{Item, ItemKind, complete, signature};
use php_taso_lsp::index::{Index, summarize};
use php_taso_lsp::infer::{Observer, Symbol, analyze};
use php_taso_lsp::parse::{Syntax, TextRange, parse};
use php_taso_lsp::project::index_directory;
use php_taso_lsp::types::Type;
use rayon::prelude::*;

use super::{Checks, split};

/// 規則のいろいろな場合を集めたモデル。
const MODELS: &str = "namespace App\\Models;
    use Illuminate\\Database\\Eloquent\\{Builder, Model, SoftDeletes};
    use Illuminate\\Database\\Eloquent\\Attributes\\{Scope, UseEloquentBuilder};
    use Illuminate\\Database\\Eloquent\\Casts\\Attribute;
    /** @property int $id */
    #[UseEloquentBuilder(ShelfBuilder::class)]
    class Shelf extends Model {
        use SoftDeletes;
        protected $casts = ['opened_at' => 'datetime', 'id' => 'integer'];
        protected function casts(): array { return ['kind' => \\App\\Enums\\PostStatus::class]; }
        public function scopeWide(Builder $query, int $width) {}
        private function scopeHidden(Builder $query) {}
        #[Scope] protected function tall(Builder $query, int $height = 2): void {}
        public function getFullNameAttribute(): string {}
        protected function shortName(): Attribute { return Attribute::get(fn (): string => ''); }
        public function posts() { return $this->hasMany(Post::class); }
        public function plain(): string {}
        private function secret() { return $this->hasMany(Post::class); }
        function inside() { INSIDE }
    }
    class ShelfBuilder extends Builder { public function dusty(int $days): static {} }";

fn index() -> Index {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/laravel");
    index_directory(&root).unwrap()
}

fn set(index: &mut Index, path: &str, source: &str) {
    let summary = summarize(parse(&LocalArena::new(), source.as_bytes()));
    index.set(path.into(), summary);
}

/// 印の前の式 `code` の候補。
fn offered(index: &mut Index, code: &str) -> Vec<Item> {
    let (source, offset) = split(&format!("<?php {code}"));
    set(index, "/tried.php", &source);
    complete(index, Syntax::Php, &source, offset).items
}

fn labels(items: &[Item], kind: ItemKind) -> Vec<&str> {
    let items = items.iter().filter(|item| item.kind == kind);
    items.map(|item| &*item.label).collect()
}

#[test]
fn aliases_have_the_members_of_their_class() {
    let items = offered(&mut index(), "Route::resou<>");
    assert!(labels(&items, ItemKind::Method).contains(&"resource"));
}

#[test]
fn arguments_given_by_laravel_are_not_written() {
    let mut index = index();
    for call in [
        "Draft::titled(<>",
        "Draft::query()->titled(<>);",
        "Draft::with('notes')->titled(wor<>)",
    ] {
        let code = format!("use App\\Models\\Draft; {call}");
        let items = offered(&mut index, &code);
        assert_eq!(labels(&items, ItemKind::Argument), ["words:"], "{call}");
        let (source, offset) = split(&format!("<?php {code}"));
        let found = signature(&index, Syntax::Php, &source, offset).expect(call);
        assert_eq!(found.symbol.to_string(), "App\\Models\\Draft::scopeTitled");
        assert_eq!((found.supplied, found.active), (1, 0), "{call}");
    }
}

#[test]
fn members_known_by_the_rules_are_offered() {
    let mut index = index();
    set(&mut index, "/models.php", &format!("<?php {MODELS}"));
    let mut checks = Checks::default();
    let mut check = |code: &str, kind, expected: &[&str], absent: &[&str]| {
        let items = offered(&mut index, code);
        let found = labels(&items, kind);
        let missing: Vec<_> = expected.iter().filter(|n| !found.contains(n)).collect();
        let extra: Vec<_> = absent.iter().filter(|n| found.contains(n)).collect();
        checks.equal(
            code,
            (missing, extra),
            (Vec::<&&str>::new(), Vec::<&&str>::new()),
        );
        let mut unique = found.clone();
        unique.sort_unstable();
        unique.dedup();
        checks.equal(code, found.len(), unique.len());
    };
    let shelf = "App\\Models\\Shelf";
    let hidden = ["scopeHidden", "hidden", "secret", "getFullNameAttribute"];
    let forwarded = [
        "wide",
        "tall",
        "dusty",
        "where",
        "whereNotNull",
        "find",
        "withTrashed",
    ];
    check(
        &format!("{shelf}::<>"),
        ItemKind::Method,
        &forwarded,
        &hidden,
    );
    let object = format!("(new {shelf})-><>");
    check(&object, ItemKind::Method, &forwarded, &["hidden", "secret"]);
    let query = format!("{shelf}::query()-><>");
    check(
        &query,
        ItemKind::Method,
        &forwarded,
        &["hidden", "save", "plain"],
    );
    let relation = "(new App\\Models\\Post)->comments()-><>";
    check(
        relation,
        ItemKind::Method,
        &["where", "latest", "create"],
        &["published"],
    );
    let relation = "(new App\\Models\\Comment)->post()-><>";
    check(
        relation,
        ItemKind::Method,
        &["published", "where"],
        &["scopePublished"],
    );
    // 列（`title`）は、索引から分からない。
    let unknown = [
        "title",
        "created_at",
        "plain",
        "secret",
        "wide",
        "shortName",
        "fullName",
    ];
    let known = [
        "full_name",
        "short_name",
        "posts",
        "opened_at",
        "kind",
        "id",
    ];
    check(&object, ItemKind::Property, &known, &unknown);
    check(&query, ItemKind::Property, &[], &known);
    let real = ["resource", "aliasMiddleware"];
    check("Route::<>", ItemKind::Method, &real, &["__call"]);
    check("Drafts::<>", ItemKind::Method, &[], &["waiting"]);
    check(
        "App\\Facades\\Drafts::<>",
        ItemKind::Method,
        &["waiting", "review"],
        &[],
    );

    // 中からは、宣言のまま呼ぶ。
    let inside = format!("{}<>", MODELS.split("INSIDE").next().unwrap());
    let inside = inside
        .replace("Shelf ", "Inner ")
        .replace("<>", "$this-><>");
    let items = offered(&mut index, &inside);
    let tall = items.iter().find(|item| item.label == "tall").unwrap();
    assert_eq!(tall.supplied, 0);
}

/// 推論が知らせてきた、名前の指すものと、式の型。
#[derive(Default)]
struct Answers {
    symbols: Vec<(TextRange, Option<Symbol>)>,
    types: Vec<(TextRange, Type)>,
}

impl Observer for Answers {
    fn reference(&mut self, range: TextRange, symbol: Option<&Symbol>) {
        self.symbols.push((range, symbol.cloned()));
    }

    fn expression(&mut self, range: TextRange, r#type: &Type) {
        self.types.push((range, r#type.clone()));
    }
}

/// 出したものはすべて、その名前を書いたときの推論の答えと、指すものも型も同じ。
#[test]
fn whatever_is_offered_is_answered() {
    let mut index = index();
    set(&mut index, "/models.php", &format!("<?php {MODELS}"));
    let mut checks = Checks::default();
    for receiver in [
        "\\App\\Models\\Shelf::",
        "\\App\\Models\\Post::",
        "(new \\App\\Models\\Shelf)->",
        "(new \\App\\Models\\Draft)->",
        "(new \\App\\Models\\User)->",
        "\\App\\Models\\Shelf::query()->",
        "\\App\\Models\\Draft::query()->",
        "(new \\App\\Models\\Post)->comments()->",
        "(new \\App\\Models\\Comment)->post()->",
        "\\App\\Facades\\Drafts::",
        "\\Route::",
        "\\DB::",
        "\\Auth::",
    ] {
        let items = offered(&mut index, &format!("{receiver}<>"));
        let items = items.iter();
        let items = items.filter(|i| matches!(i.kind, ItemKind::Method | ItemKind::Property));
        let items: Vec<_> = items.collect();
        assert!(items.len() > 1, "{receiver}");
        let failures = items.par_iter().filter_map(|item| {
            let found = answered(&index, receiver, item);
            found
                .err()
                .map(|error| format!("{receiver}{}: {error}", item.label))
        });
        checks.equal(receiver, failures.collect::<Vec<_>>(), Vec::<String>::new());
    }
}

fn answered(index: &Index, receiver: &str, item: &Item) -> Result<(), String> {
    let is_method = item.kind == ItemKind::Method;
    let call = if is_method { "()" } else { "" };
    let start = "<?php ".len();
    let source = format!("<?php {receiver}{}{call};", item.label);
    let name = TextRange::at(start + receiver.len(), item.label.len());
    let expression = TextRange::at(start, source.len() - start - 1);
    let mut answers = Answers::default();
    analyze(
        parse(&LocalArena::new(), source.as_bytes()),
        index,
        &mut answers,
    );
    let symbol = answers
        .symbols
        .into_iter()
        .find(|(range, _)| *range == name);
    let symbol = symbol.and_then(|(_, symbol)| symbol);
    let r#type = answers
        .types
        .into_iter()
        .find(|(range, _)| *range == expression);
    let r#type = r#type.map(|(_, r#type)| r#type).unwrap_or_default();
    if symbol.is_none() && !r#type.is_defined() {
        return Err("答えがない".into());
    }
    if let Some(detail) = &item.detail
        && *detail != r#type.to_string()
    {
        return Err(format!("型 {detail} と {type}"));
    }
    let Some(Symbol::Method { class, name }) = &item.symbol else {
        return if is_method {
            Err("指すものがない".into())
        } else {
            Ok(())
        };
    };
    // 候補は使うクラスで、推論は宣言しているクラスで指す。
    let found = index.method(class, name).ok_or("宣言がない")?;
    let declared = found.is_declared.then(|| Symbol::Method {
        class: found.owner.name.clone(),
        name: found.member.name.clone(),
    });
    if symbol != declared {
        return Err(format!("{declared:?} と {symbol:?}"));
    }
    let help = signature(index, Syntax::Php, &source, expression.end as usize - 1);
    match help.map(|help| help.supplied) {
        Some(supplied) if supplied != item.supplied => Err(format!("渡される引数 {supplied}")),
        None if declared.is_some() => Err("案内がない".into()),
        _ => Ok(()),
    }
}

#[test]
fn resources_offer_the_members_of_what_they_wrap() {
    let mut index = index();
    let resource = |code: &str| {
        format!(
            "class R extends \\Illuminate\\Http\\Resources\\Json\\JsonResource {{ function own() {{ {code} }} }}
            function f(\\App\\Models\\Draft $draft) {{ return new R($draft); }}"
        )
    };
    for object in ["$this", "$this->resource", "(new R(1))"] {
        let items = offered(&mut index, &resource(&format!("{object}-><>")));
        let properties = labels(&items, ItemKind::Property);
        for name in ["notes", "short_title", "body_length", "status"] {
            assert!(properties.contains(&name), "{object}->{name}");
        }
        let methods = labels(&items, ItemKind::Method);
        for name in ["notes", "titled", "save"] {
            assert!(methods.contains(&name), "{object}->{name}()");
        }
        assert_eq!(methods.contains(&"own"), object != "$this->resource");
    }
}
