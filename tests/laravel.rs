//! Laravel の規則のうち、サンプルのアプリ（`fixtures/laravel`）に正解を書いていないもの。
//!
//! 索引はサンプルのもので、Laravel のソースは本物。そこに、試すコードを 1 ファイルずつ足す。

use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::sync::atomic::AtomicBool;

use mago_allocator::LocalArena;
use php_taso_lsp::folders::Folders;
use php_taso_lsp::index::{Index, summarize};
use php_taso_lsp::infer::{Observer, Symbol, analyze};
use php_taso_lsp::parse::{TextRange, parse};
use php_taso_lsp::project::index_directory;
use php_taso_lsp::references::{Project, find};
use php_taso_lsp::rename::rename;
use php_taso_lsp::types::Type;

static SAMPLE: LazyLock<Index> = LazyLock::new(|| {
    assert!(
        root().join("vendor/autoload.php").exists(),
        "先に composer install --working-dir=tests/fixtures/laravel を実行する"
    );
    index_directory(&root()).unwrap()
});

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/laravel")
}

/// サンプルのアプリに、ファイルを足した索引。
fn index(files: &[(&str, &str)]) -> Index {
    let mut index = SAMPLE.clone();
    for (path, source) in files {
        let source = format!("<?php {source}");
        let summary = summarize(parse(&LocalArena::new(), source.as_bytes()));
        index.set(root().join(path), summary);
    }
    index
}

#[derive(Default)]
struct Shown {
    types: Vec<String>,
    symbols: Vec<(TextRange, String)>,
}

impl Observer for Shown {
    fn call(&mut self, _: TextRange, name: &str, arguments: &[Type]) {
        if name == "show" {
            self.types.extend(arguments.iter().map(ToString::to_string));
        }
    }

    fn reference(&mut self, range: TextRange, symbol: Option<&Symbol>) {
        let shown = symbol.map_or_else(|| "?".to_owned(), ToString::to_string);
        self.symbols.push((range, shown));
    }
}

const APP: &str = "app/Tried.php";

fn tried(files: &[(&str, &str)]) -> Shown {
    let index = index(files);
    let source = files.iter().find(|(path, _)| *path == APP).unwrap().1;
    let source = format!("<?php {source}");
    let mut shown = Shown::default();
    let arena = LocalArena::new();
    analyze(parse(&arena, source.as_bytes()), &index, &mut shown);
    shown
}

/// `show(...)` に渡した値の型。
#[track_caller]
fn types(source: &str, expected: &[&str]) {
    assert_eq!(tried(&[(APP, source)]).types, expected, "{source}");
}

/// 印 `‹名前›` の指すもの。
#[track_caller]
fn points(files: &[(&str, &str)], expected: &[&str]) {
    let marked = files.iter().find(|(path, _)| *path == APP).unwrap().1;
    let mut names = Vec::new();
    for (at, _) in marked.match_indices('‹') {
        let length = marked[at..].find('›').unwrap() - '‹'.len_utf8();
        let start = "<?php ".len() + marked[..at].replace(['‹', '›'], "").len();
        names.push(TextRange::at(start, length));
    }
    let source = marked.replace(['‹', '›'], "");
    let files: Vec<_> = files
        .iter()
        .map(|(path, text)| (*path, if *path == APP { &*source } else { *text }))
        .collect();
    let shown = tried(&files);
    let found: Vec<_> = names
        .iter()
        .map(|name| {
            let mut symbols = shown.symbols.iter().filter(|(range, _)| range == name);
            symbols.next_back().map_or("-", |(_, symbol)| symbol)
        })
        .collect();
    assert_eq!(found, expected, "{marked}");
}

#[test]
fn aliases_give_way_to_classes_of_the_application() {
    let uses = r"use Cache; \‹DB›::table('x'); ‹Cache›::‹get›('x'); ‹Nothing›::x();";
    points(
        &[(APP, uses)],
        &[
            r"Illuminate\Support\Facades\DB",
            r"Illuminate\Support\Facades\Cache",
            r"Illuminate\Cache\Repository::get",
            "?",
        ],
    );
    points(
        &[
            (APP, uses),
            ("app/DB.php", "class DB {}"),
            ("app/Cache.php", "class Cache { static function get() {} }"),
        ],
        &["DB", "Cache", "Cache::get", "?"],
    );
    // 名前空間の中で `use` を書かなければ、別名ではない。
    points(&[(APP, r"namespace App; ‹DB›::‹table›('x');")], &["?", "?"]);
}

#[test]
fn aliases_come_from_the_configuration_and_packages() {
    let uses = "‹Shop›::x(); ‹DB›::x(); ‹Bar›::x();";
    let shop = ("app/Shop.php", r"namespace App; class Shop {}");
    let packages = (
        "bootstrap/cache/packages.php",
        r"return array('taso/bar' => array('aliases' => array('Bar' => 'App\\Shop')));",
    );
    let extended = r"use Illuminate\Support\Facades\Facade;
        return ['aliases' => Facade::defaultAliases()->merge(['Shop' => App\Shop::class])->toArray()];";
    points(
        &[(APP, uses), shop, packages, ("config/app.php", extended)],
        &[r"App\Shop", r"Illuminate\Support\Facades\DB", r"App\Shop"],
    );
    // すべてを書き並べた設定では、書いていないものは使えない。
    let listed = r"return ['aliases' => ['Shop' => App\Shop::class]];";
    points(
        &[(APP, uses), shop, ("config/app.php", listed)],
        &[r"App\Shop", "?", "?"],
    );
}

#[test]
fn facades_lead_to_what_the_container_builds() {
    points(
        &[(
            APP,
            r"namespace App; use Illuminate\Support\Facades\{Bus, Gate, Log, Mail, Http, Broadcast};
            Bus::‹dispatchSync›(1); Gate::‹define›('a', 'b'); Log::‹info›('x'); Mail::‹fake›();
            Http::‹withToken›('x'); Broadcast::‹channel›('x', fn () => true);",
        )],
        &[
            r"Illuminate\Bus\Dispatcher::dispatchSync",
            r"Illuminate\Auth\Access\Gate::define",
            r"Illuminate\Log\LogManager::info",
            r"Illuminate\Support\Facades\Mail::fake",
            r"Illuminate\Http\Client\PendingRequest::withToken",
            // 設定のドライバーで決まり、契約にも宣言がない。
            "?",
        ],
    );
}

#[test]
fn names_bound_to_different_classes_are_unknown() {
    let facade = r"namespace App; use Illuminate\Support\Facades\Facade; use Illuminate\Support\ServiceProvider;
        class A { function go(): int {} } class B { function go(): int {} }
        class F extends Facade { protected static function getFacadeAccessor() { return 'thing'; } }
        class P extends ServiceProvider { function register() { $this->app->bind('thing', fn () => new A); } }";
    let uses = r"namespace App; F::‹go›();";
    points(&[(APP, uses), ("app/F.php", facade)], &[r"App\A::go"]);
    let other = r"namespace App; class Q extends \Illuminate\Support\ServiceProvider {
        function register() { $this->app->bind('thing', function ($app): B { return $app->x(); }); } }";
    points(
        &[(APP, uses), ("app/F.php", facade), ("app/Q.php", other)],
        &["?"],
    );
}

#[test]
fn models_pass_calls_to_their_query() {
    types(
        r"use App\Models\Post;
        show(Post::query(), Post::orderBy('id'), Post::where('id', 1)->orderBy('id'), Post::count());
        show((new Post)->where('id', 1), (new Post)->toSql());",
        &[
            r"Illuminate\Database\Eloquent\Builder<App\Models\Post>",
            r"Illuminate\Database\Eloquent\Builder<App\Models\Post>",
            r"Illuminate\Database\Eloquent\Builder<App\Models\Post>",
            "int",
            r"Illuminate\Database\Eloquent\Builder<App\Models\Post>",
            "string",
        ],
    );
    points(
        &[(
            APP,
            r"use App\Models\Post; Post::‹nothing›(); Post::‹save›();",
        )],
        &["?", r"Illuminate\Database\Eloquent\Model::save"],
    );
}

#[test]
fn models_can_choose_their_own_builder_and_collection() {
    let models = r"namespace App; use Illuminate\Database\Eloquent\{Model, Builder, Collection};
        use Illuminate\Database\Eloquent\Attributes\{UseEloquentBuilder, CollectedBy};
        /** @extends Builder<Item> */ class ItemQuery extends Builder { function cheap(): static {} }
        class Items extends Collection {}
        #[UseEloquentBuilder(ItemQuery::class)] #[CollectedBy(Items::class)]
        class Item extends Model { function scopeNew($query) {} }
        class Old extends Model { function newEloquentBuilder($query): ItemQuery {} }
        class Shop extends Model { function items() { return $this->hasMany(Item::class); } }";
    points(
        &[
            (
                APP,
                r"namespace App; Item::‹cheap›()->‹new›()->‹cheap›(); Old::‹cheap›(); (new Shop)->items()->‹cheap›();",
            ),
            ("app/Item.php", models),
        ],
        &[
            r"App\ItemQuery::cheap",
            r"App\Item::scopeNew",
            r"App\ItemQuery::cheap",
            r"App\ItemQuery::cheap",
            r"App\ItemQuery::cheap",
        ],
    );
    let shown = tried(&[
        (
            APP,
            r"namespace App; show((new Shop)->items, Item::all(), Item::new()->get(), (new Shop)->items()->get());",
        ),
        ("app/Item.php", models),
    ]);
    assert_eq!(shown.types, [r"App\Items"; 4]);
}

#[test]
fn scopes_return_the_query_they_were_called_on() {
    let model = r"namespace App; use Illuminate\Database\Eloquent\{Model, Builder};
        use Illuminate\Database\Eloquent\Attributes\Scope;
        class Item extends Model {
            function scopeA($query) {} function scopeB(Builder $query): Builder {} function scopeC($query): int {}
            #[Scope] protected function d(Builder $query, int $x): void { $this->d($query, 1); show($this->d($query, 1)); }
            function items() { return $this->hasMany(self::class); }
        }";
    let shown = tried(&[
        (
            APP,
            r"namespace App; show(Item::a(), Item::b(), Item::c(), Item::d(1), Item::query()->d(1));
            show((new Item)->items()->a());",
        ),
        ("app/Item.php", model),
    ]);
    let query = r"Illuminate\Database\Eloquent\Builder<App\Item>";
    assert_eq!(
        shown.types,
        [
            query,
            query,
            "int",
            query,
            query,
            r"Illuminate\Database\Eloquent\Relations\HasMany<App\Item,App\Item>",
        ]
    );
    // クラスの中からは、メソッドとしてそのまま呼べる。
    assert_eq!(tried(&[(APP, model)]).types, ["void"]);
}

#[test]
fn casts_follow_inheritance() {
    let shown = tried(&[(
        APP,
        r"namespace App; use Illuminate\Database\Eloquent\{Model, Casts\AsCollection};
        use Illuminate\Contracts\Database\Eloquent\CastsAttributes;
        class Money { } class AsMoney implements CastsAttributes {
            function get($model, $key, $value, $attributes): Money {} function set($model, $key, $value, $attributes) {} }
        class Base extends Model {
            protected $casts = ['a' => 'int', 'b' => 'int'];
            protected function casts(): array { return ['c' => 'boolean', 'd' => 'decimal:2']; } }
        class Child extends Base {
            protected $casts = ['b' => 'float'];
            protected function casts(): array { return [...parent::casts(), 'd' => 'immutable_date', 'e' => AsMoney::class,
                'f' => AsCollection::class.':x', 'g' => some(), 'h' => 'encrypted:array', 'i' => Gone::class]; } }
        class Only extends Base { protected function casts(): array { return ['e' => 'int']; } }
        $x = new Child; show($x->a, $x->b, $x->c, $x->d, $x->e, $x->f, $x->g, $x->h, $x->i, $x->z);
        $x = new Only; show($x->a, $x->c);",
    )]);
    assert_eq!(
        shown.types,
        [
            "<missing>",
            "?float",
            "?bool",
            r"?Carbon\CarbonImmutable",
            r"?App\Money",
            r"?Illuminate\Support\Collection<int|string,mixed>",
            "<missing>",
            "?array",
            "<missing>",
            "<missing>",
            "?int",
            "<missing>",
        ]
    );
}

#[test]
fn attributes_win_over_relations_and_documented_types_win_over_both() {
    let shown = tried(&[(
        APP,
        r"namespace App; use Illuminate\Database\Eloquent\{Model, Casts\Attribute};
        /** @property string $kids */
        class Item extends Model {
            public $real = 1;
            function getBothAttribute(): int {} function both() { return $this->hasMany(self::class); }
            function kids() { return $this->hasMany(self::class); }
            function plain(): Attribute {} function other(): string {} function to() { return $this->morphTo(); }
            function getRealAttribute(): string {}
        }
        $x = new Item; show($x->both, $x->kids, $x->plain, $x->other, $x->to, $x->real, $x->save, Item::$both);",
    )]);
    assert_eq!(
        shown.types,
        [
            "int",
            "string",
            "<missing>",
            "<missing>",
            r"?Illuminate\Database\Eloquent\Model",
            "<missing>",
            "<missing>",
            "<missing>"
        ]
    );
}

#[test]
fn users_are_the_configured_model() {
    let uses = r"use Illuminate\Support\Facades\Auth; function f(Illuminate\Http\Request $request) {
        show(Auth::user(), $request->user(), Auth::guard('x')->user()); }";
    types(uses, &[r"?App\Models\User"; 3]);
    // どのモデルか決まらなければ、宣言の型のまま。
    let auth = r"return ['providers' => [
        'users' => ['driver' => 'eloquent', 'model' => env('AUTH_MODEL', App\Models\User::class)],
        'staff' => ['driver' => 'eloquent', 'model' => App\Models\Post::class]]];";
    let shown = tried(&[(APP, uses), ("config/auth.php", auth)]);
    assert_eq!(
        shown.types,
        [
            r"?Illuminate\Contracts\Auth\Authenticatable",
            "mixed",
            r"?Illuminate\Contracts\Auth\Authenticatable"
        ]
    );
}

#[test]
fn routes_name_methods_in_strings() {
    let controller = (
        "app/C.php",
        "namespace App; class C { function a() {} function b() {} } class D { function a() {} }",
    );
    points(
        &[
            (
                APP,
                r"use Illuminate\Support\Facades\Route; use App\{C, D};
                Route::get('/', 'App\C@‹a›')->name('‹a›'); Route::match(['get'], '/', [C::class, '‹b›']);
                Route::middleware('x')->post('/', [C::class, '‹a›']); $data = [C::class, '‹a›'];
                Route::get('/', '‹a›'); Route::get('/', [C::class, '‹none›']);
                Route::middleware('x')->controller(C::class)->group(function () {
                    Route::prefix('x')->group(fn () => Route::put('/', '‹a›'));
                    Route::controller(D::class)->group(function () { Route::get('/', '‹a›'); });
                    other('/', '‹a›');
                });",
            ),
            controller,
        ],
        &[
            r"App\C::a",
            "-",
            r"App\C::b",
            r"App\C::a",
            "-",
            "-",
            "-",
            r"App\C::a",
            r"App\D::a",
            "-",
        ],
    );
}

#[test]
fn relations_are_named_in_strings() {
    points(
        &[(
            APP,
            r"use App\Models\{Post, User};
            Post::with(['‹author›.‹posts›' => fn () => 1, '‹comments›:id,body', '‹nothing›.‹author›']);
            User::has('‹posts›.‹comments›', '>=', '‹posts›'); (new Other)->with('‹author›');
            (new Post)->load('‹comments› as c');",
        )],
        &[
            r"App\Models\Post::author",
            r"App\Models\User::posts",
            r"App\Models\Post::comments",
            "-",
            "-",
            r"App\Models\User::posts",
            r"App\Models\Post::comments",
            "-",
            "-",
            r"App\Models\Post::comments",
        ],
    );
}

#[test]
fn nothing_happens_without_laravel() {
    let source = "<?php class Model { } use DB; DB::x(); (new Model)->where(1); app('db');";
    let mut index = Index::default();
    let arena = LocalArena::new();
    let program = parse(&arena, source.as_bytes());
    index.set("a.php".into(), summarize(program));
    let mut shown = Shown::default();
    analyze(program, &index, &mut shown);
    let known = shown.symbols.iter().filter(|(_, symbol)| symbol != "?");
    let known: Vec<_> = known.map(|(_, symbol)| &**symbol).collect();
    assert_eq!(known, ["Model"]);
}

const TOPIC: &str = r"namespace App; use Illuminate\Database\Eloquent\{Model, Casts\Attribute};
    class Topic extends Model { function scopeHot($query) {} function getLongNameAttribute(): string {}
        protected function shortName(): Attribute {} function notes() { return $this->hasMany(Topic::class); } }
    class Movie extends Model { function scopeHot($query) {} function notes() { return $this->hasMany(Movie::class); } }";
const TOPIC_USES: &str = r"namespace App; function f(Topic $t, Movie $m, $x) {
    Topic::hot()->hot(); Movie::hot(); $x->hot(); $t->long_name; $m->long_name; $t->short_name; $t->notes; $m->notes;
    Topic::with('notes.notes'); Movie::with('notes'); $y = ['notes']; }";

fn searched<T>(run: impl FnOnce(&Project) -> T) -> T {
    let files = [("app/Topic.php", TOPIC), (APP, TOPIC_USES)];
    let index = index(&files);
    run(&Project {
        index: &index,
        folders: &Folders::new([root()]),
        read: &|path| {
            let name = path.strip_prefix(root()).ok()?.to_str()?;
            match files.iter().find(|(file, _)| *file == name) {
                Some((_, source)) => Some(format!("<?php {source}").into_bytes()),
                None => std::fs::read(path).ok(),
            }
        },
        cancelled: &AtomicBool::new(false),
    })
}

fn method(name: &str) -> Symbol {
    Symbol::Method {
        class: r"App\Topic".into(),
        name: name.into(),
    }
}

/// 参照と、分からないものの、使うところの式。
fn used(name: &str) -> (Vec<String>, Vec<String>) {
    let source = format!("<?php {TOPIC_USES}");
    // 名前の前後が分かるように、`;` までを見せる。
    let show = |range: TextRange| {
        let start = source[..range.start as usize].rfind([';', '{']).unwrap() + 1;
        let expression = source[start..range.start as usize].trim_start();
        format!(
            "{expression}‹{}›",
            &source[range.start as usize..range.end as usize]
        )
    };
    searched(|project| {
        let found = find(project, &root().join(APP), &method(name)).unwrap();
        let shown = |places: Vec<php_taso_lsp::references::Location>| {
            let places = places.into_iter().filter(|l| l.path.ends_with(APP));
            places.map(|l| show(l.range)).collect()
        };
        (shown(found.references), shown(found.maybe))
    })
}

#[test]
fn references_follow_the_other_spellings() {
    let (found, maybe) = used("scopeHot");
    assert_eq!(found, ["Topic::‹hot›", "Topic::hot()->‹hot›"]);
    assert_eq!(maybe, ["$x->‹hot›"]);
    let (found, maybe) = used("getLongNameAttribute");
    assert_eq!(found, ["$t->‹long_name›"]);
    assert_eq!(maybe, Vec::<String>::new());
    let (found, maybe) = used("shortName");
    assert_eq!(found, ["$t->‹short_name›"]);
    assert_eq!(maybe, Vec::<String>::new());
    let (found, maybe) = used("notes");
    assert_eq!(
        found,
        [
            "$t->‹notes›",
            "Topic::with('‹notes›",
            "Topic::with('notes.‹notes›"
        ]
    );
    // 配列の値として書いただけのものは、関係の名前とは言えない。
    assert_eq!(maybe, Vec::<String>::new());
}

#[test]
fn renaming_reports_the_other_spellings_and_edits_known_strings() {
    searched(|project| {
        let path = root().join(APP);
        let scope = rename(project, &path, &method("scopeHot"), "scopeNew").unwrap();
        assert_eq!(scope.edits.len(), 1);
        assert_eq!(scope.maybe.len(), 3);
        let relation = rename(project, &path, &method("notes"), "memos").unwrap();
        assert_eq!(relation.edits.len(), 4);
        assert_eq!(relation.maybe.len(), 0);
    });
}

#[test]
fn queries_and_collections_know_their_model() {
    let post = r"App\Models\Post";
    let posts = r"Illuminate\Database\Eloquent\Collection<int,App\Models\Post>";
    let comment = r"?App\Models\Comment";
    types(
        r"use App\Models\Post; function f(Post $post) {
        show(Post::find(1), Post::find([1]), Post::findOrFail(1), Post::create([]), Post::all());
        show(Post::where('a', 1)->orderBy('b')->get(), Post::get()->first(), Post::get()[0]);
        show(Post::get()->filter(fn ($p) => show($p))->values());
        show($post->newQuery()->first(), Post::query()->count());
        foreach (Post::get() as $k => $p) { show($k, $p, $p->comments->first()); } }",
        &[
            r"?App\Models\Post",
            posts,
            post,
            post,
            posts,
            posts,
            r"?App\Models\Post",
            post,
            post,
            posts,
            r"?App\Models\Post",
            "int",
            "int",
            post,
            comment,
        ],
    );
}

/// 関係は、自身にないメソッドを相手のモデルのクエリに渡し、クエリの代わりに自身を返す。
#[test]
fn relations_forward_to_the_query_of_the_related_model() {
    let comment = r"?App\Models\Comment";
    types(
        r"use App\Models\{Post, User}; function f(Post $post, User $user) {
        show($post->comments()->first(), $post->comments()->where('a', 1)->first());
        show($post->comments()->orderBy('a'), $post->comments()->with('x'), $post->comments()->count());
        show($post->comments()->create([]), $post->author()->first());
        show($user->posts()->published()->get()); }",
        &[
            comment,
            comment,
            r"Illuminate\Database\Eloquent\Relations\HasMany<App\Models\Comment,App\Models\Post>",
            r"Illuminate\Database\Eloquent\Relations\HasMany<App\Models\Comment,App\Models\Post>",
            "int",
            r"App\Models\Comment",
            r"?App\Models\User",
            r"Illuminate\Database\Eloquent\Collection<int,App\Models\Post>",
        ],
    );
}

#[test]
fn helpers_depend_on_their_arguments() {
    types(
        r"use App\Models\Post;
        show(app(), app(Post::class), app('db'), resolve(Post::class), app('nothing'));
        show(request(), request('x'), auth(), auth()->user(), auth('web'));
        show(response(), response('x'), response()->json([]), view(), view('x'));
        show(config(), config('x'), collect([1, 2]), collect(Post::get())->first());",
        &[
            r"Illuminate\Foundation\Application",
            r"App\Models\Post",
            r"Illuminate\Database\DatabaseManager",
            r"App\Models\Post",
            "mixed",
            r"Illuminate\Http\Request",
            "mixed",
            r"Illuminate\Contracts\Auth\Factory",
            r"?App\Models\User",
            r"Illuminate\Contracts\Auth\Guard",
            r"Illuminate\Contracts\Routing\ResponseFactory",
            r"Illuminate\Http\Response",
            r"Illuminate\Http\JsonResponse",
            r"Illuminate\Contracts\View\Factory",
            r"Illuminate\Contracts\View\View",
            r"Illuminate\Config\Repository",
            "mixed",
            r"Illuminate\Support\Collection<int,int>",
            r"?App\Models\Post",
        ],
    );
}

/// 関係の名前は、入れ子の配列・クラスのプロパティ・分からない相手でも読むこと。
#[test]
fn relation_names_are_read_wherever_laravel_takes_them() {
    points(
        &[(
            APP,
            r"use App\Models\Post; use Illuminate\Database\Eloquent\{Builder, Model};
            class T extends Model {
                protected $with = ['‹notes›']; protected $touches = ['‹none›']; protected $appends = ['‹long_name›'];
                public function notes() { return $this->hasMany(Post::class); }
                public function getLongNameAttribute(): string { return ''; }
                public function setCodeAttribute($code) {}
            }
            function f(T $t, Post $p) {
                T::with(['‹notes›' => ['‹author›', 'comments' => fn ($q) => $q]]);
                $t->relationLoaded('‹notes›'); $t->append('‹long_name›'); T::get()->pluck('‹notes›');
                T::where('‹long_name›', 1); T::create(['‹code›' => 1, '‹long_name›' => 2]); trans('‹notes›');
                ['‹notes›' => 1]; view('‹notes›', ['‹notes›' => $t]);
            }",
        )],
        &[
            r"T::notes",
            "-",
            r"T::getLongNameAttribute",
            r"T::notes",
            r"App\Models\Post::author",
            r"T::notes",
            r"T::getLongNameAttribute",
            r"T::notes",
            "-",
            r"T::setCodeAttribute",
            "-",
            "-",
            "-",
            "-",
            "-",
        ],
    );
}

const RESOURCE: &str =
    r"use App\Models\{Post, User, Draft}; use Illuminate\Http\Resources\Json\JsonResource;";

/// API リソースの包むものは、書かれた型か、渡している値から決め、食い違えば答えないこと。
#[test]
fn resources_know_what_they_wrap() {
    let shown = |code: &str| tried(&[(APP, &format!("{RESOURCE} {code}"))]).types;
    let wrapped = |code: &str| {
        let mut types = shown(&format!(
            "{code} class R extends JsonResource {{ function f() {{ show($this->resource); }} }}"
        ));
        assert_eq!(types.len(), 1);
        types.remove(0)
    };
    let post = r"App\Models\Post";
    assert_eq!(wrapped("function f(Post $p) { return new R($p); }"), post);
    assert_eq!(
        wrapped("function f(?Post $p) { return R::make($p); }"),
        post
    );
    assert_eq!(
        wrapped("function f() { return R::collection(Post::where('a', 1)->get()); }"),
        post
    );
    assert_eq!(
        wrapped("function f() { $p = Post::findOrFail(1); return new R($p->load('author')); }"),
        post
    );
    assert_eq!(
        wrapped("class P extends Post { function f() { return new R($this); } }"),
        "P"
    );
    // どちらも渡すなら、決まらない。名前が合うだけでも決めない。
    let unknown = wrapped("function f(Post $p, User $u) { new R($p); new R($u); }");
    assert_eq!(unknown, "mixed");
    assert_eq!(wrapped(""), "mixed");
    // 何度も入れた変数は、どちらか分からない。
    assert_eq!(
        wrapped("function f(Post $p, $x) { $p = $x; return new R($p); }"),
        "mixed"
    );
    // リソースどうしで渡し合っても、止まる。
    for code in [
        "class R extends JsonResource { function f() { new R($this); show($this->author); } }",
        "/** @mixin S */ class R extends JsonResource { function f() { show($this->author); $this->g(); } }
         /** @mixin R */ class S extends JsonResource {}",
    ] {
        assert_eq!(shown(code).len(), 1, "{code}");
    }
    // 書いた型が優先し、親のクラスにも通じる。
    let documented = [
        "/** @mixin Post */ class R extends JsonResource { function f() { show($this->resource, $this->author); } }",
        "/** @property Post $resource */ class R extends JsonResource { function f() { show($this->resource, $this->author); } }",
        "/** @mixin Post */ class B extends JsonResource {} class R extends B { function f() { show($this->resource, $this->author); } }",
        "class R extends JsonResource { function __construct(Post $resource) {} function f() { show($this->resource, $this->author); } }",
    ];
    for code in documented {
        assert_eq!(shown(code), [post, r"?App\Models\User"], "{code}");
    }
}

#[test]
fn resources_pass_unknown_members_to_what_they_wrap() {
    points(
        &[(
            APP,
            &format!(
                "{RESOURCE} /** @mixin Draft */ class R extends JsonResource {{
                    function own() {{}}
                    function f() {{
                        $this->‹notes›; $this->resource->‹notes›; $this->‹notes›(); $this->‹own›(); $this->‹short_title›;
                        $this->whenLoaded('‹notes›'); $this->whenHas('‹short_title›'); $this->‹none›; $this->‹resolve›();
                    }}
                }}"
            ),
        )],
        &[
            r"App\Models\Draft::notes",
            r"App\Models\Draft::notes",
            r"App\Models\Draft::notes",
            r"R::own",
            r"App\Models\Draft::getShortTitleAttribute",
            r"App\Models\Draft::notes",
            r"App\Models\Draft::getShortTitleAttribute",
            "?",
            r"Illuminate\Http\Resources\Json\JsonResource::resolve",
        ],
    );
}

/// 包んだモデルの関係を改名すると、リソースの中も書き換わること。
#[test]
fn renaming_a_relation_edits_the_resources() {
    let index = index_directory(&root()).unwrap();
    let cancelled = AtomicBool::new(false);
    let project = Project {
        index: &index,
        folders: &Folders::new([root()]),
        read: &|path| std::fs::read(path).ok(),
        cancelled: &cancelled,
    };
    let comments = Symbol::Method {
        class: r"App\Models\Post".into(),
        name: "comments".into(),
    };
    let renamed = rename(
        &project,
        &root().join("app/Models/Post.php"),
        &comments,
        "replies",
    )
    .unwrap();
    let count = |places: &[php_taso_lsp::references::Location], file: &str| {
        let path = root().join("app/Http/Resources").join(file);
        places.iter().filter(|place| place.path == path).count()
    };
    assert_eq!(count(&renamed.edits, "PostResource.php"), 3);
    assert_eq!(count(&renamed.maybe, "SummaryResource.php"), 2);
    assert_eq!(count(&renamed.edits, "SummaryResource.php"), 0);
}

#[test]
fn accessors_and_relations_are_found_wherever_they_are_declared() {
    // 宣言する場所ごとに、古い形のアクセサー・`Attribute` のアクセサー・関係を、ほかにない名前で置く。
    let members = |place: &str| {
        let upper = place[..1].to_uppercase() + &place[1..];
        format!(
            "function get{upper}OldAttribute(): string {{}}
            /** @return Attribute<int, never> */ function {place}New(): Attribute {{}}
            function {place}Owner() {{ return $this->belongsTo(Other::class); }}"
        )
    };
    let places = ["own", "parent", "used", "nested", "mixed", "deeper"];
    let [own, parent, used, nested, mixed, deeper] = places.map(members);
    let shown: String = places
        .iter()
        .map(|place| format!("show($x->{place}Old, $x->{place}New, $x->{place}Owner);"))
        .collect();
    let source = format!(
        r"namespace App; use Illuminate\Database\Eloquent\{{Model, Casts\Attribute}};
        class Other extends Model {{}}
        trait Nested {{ {nested} }}
        trait Used {{ use Nested; {used} }}
        class Deeper {{ {deeper} }}
        /** @mixin Deeper */ class Mixed1 {{ {mixed} }}
        class Base extends Model {{ {parent} }}
        /** @mixin Mixed1 */ class Item extends Base {{ use Used; {own} }}
        $x = new Item; {shown}"
    );
    types(
        &source,
        &["string", "int", r"?App\Other"].repeat(places.len()),
    );
    points(
        &[(
            APP,
            &source.replace(
                "$x = new Item;",
                "$x = new Item; $x->‹ownOld›; $x->‹parentNew›; $x->‹nestedOwner›; $x->‹deeperOld›;",
            ),
        )],
        &[
            r"App\Item::getOwnOldAttribute",
            r"App\Base::parentNew",
            r"App\Nested::nestedOwner",
            r"App\Deeper::getDeeperOldAttribute",
        ],
    );
}

#[test]
fn accessors_and_relations_are_found_through_aliases_contracts_and_mixins() {
    // トレイトの `as` の別名。
    types(
        r"namespace App; use Illuminate\Database\Eloquent\Model;
        class Other extends Model {}
        trait Renamed { public function makeAliased(): string {}
            public function makeFriend() { return $this->belongsTo(Other::class); } }
        class Item extends Model {
            use Renamed { makeAliased as public getAliasedAttribute; makeFriend as public friend; }
        }
        $x = new Item; show($x->aliased, $x->friend);",
        &["string", r"?App\Other"],
    );
    // 抽象モデルの実装するインターフェースにだけある宣言。
    types(
        r"namespace App; use Illuminate\Database\Eloquent\{Model, Casts\Attribute, Relations\BelongsTo};
        class Other extends Model {}
        interface Contract {
            function getPromisedAttribute(): string;
            /** @return Attribute<int, never> */ function counted(): Attribute;
            /** @return BelongsTo<Other, $this> */ function keeper(): BelongsTo;
        }
        abstract class Item extends Model implements Contract {}
        function f(Item $x) { show($x->promised, $x->counted, $x->keeper); }",
        &["string", "int", r"?App\Other"],
    );
    // 互いに `@mixin` するクラス。どこにもない名前でも止まる。
    types(
        r"namespace App; use Illuminate\Database\Eloquent\Model;
        /** @mixin Second */ class First { function getFirstlyAttribute(): int {} }
        /** @mixin First */ class Second { function getSecondlyAttribute(): string {} }
        /** @mixin First */ class Item extends Model {}
        $x = new Item; show($x->firstly, $x->secondly, $x->nowhere);",
        &["int", "string", "<missing>"],
    );
}

#[test]
fn accessors_are_matched_by_name_for_each_model() {
    // メソッドの名前は大文字と小文字を区別せず、`_` は除いて比べる。`Model` のメソッドは読まれない。
    types(
        r"namespace App; use Illuminate\Database\Eloquent\{Model, Casts\Attribute};
        class Item extends Model {
            function GETSHOUTATTRIBUTE(): string {}
            function getFooBarAttribute(): string {}
            /** @return Attribute<int, never> */ function bazQux(): Attribute {}
        }
        $x = new Item; show($x->shout, $x->foo_bar, $x->baz_qux, $x->save, $x->getKey);",
        &["string", "string", "int", "<missing>", "<missing>"],
    );
    // 同じ名前のアクセサーは、モデルごとに決まる。
    types(
        r"namespace App; use Illuminate\Database\Eloquent\Model;
        class Left extends Model { function getLabelAttribute(): int {} }
        class Right extends Model { function getLabelAttribute(): string {} }
        class Bare extends Model {}
        show((new Left)->label, (new Right)->label, (new Bare)->label, (new Left)->label);",
        &["int", "string", "<missing>", "int"],
    );
}
