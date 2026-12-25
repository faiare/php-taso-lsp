//! マイグレーションから分かる、Eloquent モデルの列。
//!
//! 索引はサンプルのもので、Laravel のソースは本物。そこに、マイグレーションと試すコードを足す。
//! サンプルの表（`users`・`posts`・`comments`）とは重ならない名前を使う。

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use mago_allocator::LocalArena;
use php_taso_lsp::completion::{ItemKind, complete};
use php_taso_lsp::index::{Index, summarize};
use php_taso_lsp::infer::{Observer, analyze};
use php_taso_lsp::parse::{Syntax, TextRange, parse};
use php_taso_lsp::project::index_directory;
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

const APP: &str = "app/Tried.php";

/// 試すコードの始まり。
const HEAD: &str = r"namespace App;
    use Illuminate\Database\Eloquent\{Model, SoftDeletes, Casts\Attribute};
    use Illuminate\Database\Eloquent\Attributes\{Table, WithoutTimestamps};
    use Illuminate\Database\Eloquent\Relations\Pivot;
    use Illuminate\Http\Resources\Json\JsonResource;
    ";

fn set(index: &mut Index, path: &str, source: &str) {
    let source = format!("<?php {source}");
    let summary = summarize(parse(&LocalArena::new(), source.as_bytes()));
    index.set(root().join(path), summary);
}

/// サンプルのアプリに、ファイルを足した索引。
fn index(files: &[(&str, &str)]) -> Index {
    let mut index = SAMPLE.clone();
    for (path, source) in files {
        set(&mut index, path, source);
    }
    index
}

/// `up` を持つマイグレーション。`members` はクラスのほかの宣言。
fn migration_with(members: &str, up: &str) -> String {
    format!(
        r"use Illuminate\Database\Migrations\Migration;
        use Illuminate\Database\Schema\Blueprint;
        use Illuminate\Support\Facades\{{DB, Schema}};
        return new class extends Migration {{ {members} public function up(): void {{ {up} }} }};"
    )
}

fn migration(up: &str) -> String {
    migration_with("", up)
}

/// 表を作る文。
fn create(table: &str, columns: &str) -> String {
    format!("Schema::create('{table}', function (Blueprint $table) {{ {columns} }});")
}

/// 表を変える文。
fn alter(table: &str, columns: &str) -> String {
    format!("Schema::table('{table}', function (Blueprint $table) {{ {columns} }});")
}

/// 順に番号を付けたマイグレーションのある索引。
fn migrated(ups: &[&str]) -> Index {
    let mut index = SAMPLE.clone();
    for (number, up) in ups.iter().enumerate() {
        let path = format!("database/migrations/2026_02_01_{number:06}_step.php");
        set(&mut index, &path, &migration(up));
    }
    index
}

#[derive(Default)]
struct Shown(Vec<String>);

impl Observer for Shown {
    fn call(&mut self, _: TextRange, name: &str, arguments: &[Type]) {
        if name == "show" {
            self.0.extend(arguments.iter().map(ToString::to_string));
        }
    }
}

/// `code` を足して、`show(...)` に渡した値の型を得る。
fn shown(index: &Index, code: &str) -> Vec<String> {
    let mut index = index.clone();
    let code = format!("{HEAD}{code}");
    set(&mut index, APP, &code);
    let source = format!("<?php {code}");
    let mut shown = Shown::default();
    let arena = LocalArena::new();
    analyze(parse(&arena, source.as_bytes()), &index, &mut shown);
    shown.0
}

/// モデル `App\Item`（表は `items`）の、`names` の型。
fn items(index: &Index, names: &[&str]) -> Vec<String> {
    let values: Vec<_> = names.iter().map(|name| format!("$x->{name}")).collect();
    let code = format!(
        "class Item extends Model {{}} $x = new Item; show({});",
        values.join(", ")
    );
    shown(index, &code)
}

/// 印 `<>` の位置に出るプロパティの名前。
fn offered(index: &Index, code: &str) -> Vec<String> {
    let mut index = index.clone();
    let marked = format!("<?php {HEAD}{code}");
    let offset = marked.find("<>").expect("`<>` がない");
    let source = marked.replacen("<>", "", 1);
    set(&mut index, APP, &source["<?php ".len()..]);
    let found = complete(&index, Syntax::Php, &source, offset).items;
    let properties = found
        .into_iter()
        .filter(|item| item.kind == ItemKind::Property);
    properties.map(|item| item.label).collect()
}

/// `App\Item` の列のうち、`names` にあるものが何度ずつ出るか。
#[track_caller]
fn has_columns(index: &Index, present: &[&str], absent: &[&str]) {
    let found = offered(index, "class Item extends Model {} (new Item)-><>");
    let count = |name: &str| found.iter().filter(|label| *label == name).count();
    for name in present {
        assert_eq!(count(name), 1, "{name} が 1 度出る: {found:?}");
    }
    for name in absent {
        assert_eq!(count(name), 0, "{name} は出ない: {found:?}");
    }
}

const STRING: &str = "?string";
const INT: &str = "?int";
const CARBON: &str = r"?Illuminate\Support\Carbon";
const MISSING: &str = "<missing>";

#[test]
fn integer_columns_are_nullable_integers() {
    let index = migrated(&[&create(
        "items",
        "$table->id(); $table->foreignId('owner_id'); $table->integer('a'); $table->bigInteger('b');
         $table->unsignedTinyInteger('c'); $table->smallInteger('d'); $table->unsignedBigInteger('e');",
    )]);
    assert_eq!(
        items(&index, &["id", "owner_id", "a", "b", "c", "d", "e"]),
        [INT; 7]
    );
}

#[test]
fn textual_columns_and_uncast_dates_are_nullable_strings() {
    let index = migrated(&[&create(
        "items",
        "$table->string('a'); $table->text('b'); $table->longText('c'); $table->enum('d', ['x']);
         $table->json('e'); $table->uuid(); $table->char('f', 2); $table->date('g');
         $table->dateTime('h'); $table->timestamp('i')->nullable();",
    )]);
    let names = ["a", "b", "c", "d", "e", "uuid", "f", "g", "h", "i"];
    assert_eq!(items(&index, &names), [STRING; 10]);
}

#[test]
fn boolean_columns_are_booleans_or_integers() {
    let index = migrated(&[&create("items", "$table->boolean('a');")]);
    let found = items(&index, &["a"]);
    let mut parts: Vec<_> = found[0].split('|').collect();
    parts.sort_unstable();
    assert_eq!(parts, ["bool", "int", "null"], "{found:?}");
}

#[test]
fn columns_of_uncertain_types_are_offered_without_a_type() {
    let index = migrated(&[&create(
        "items",
        r"$table->decimal('a'); $table->float('b'); $table->binary('c');
          $table->foreignIdFor(\App\Models\User::class);",
    )]);
    assert_eq!(items(&index, &["a", "b", "c", "user_id"]), [MISSING; 4]);
    has_columns(&index, &["a", "b", "c", "user_id"], &[]);
}

#[test]
fn columns_with_default_names_are_added() {
    let index = migrated(&[&create(
        "items",
        "$table->id(); $table->uuid(); $table->ulid(); $table->ipAddress(); $table->macAddress();
         $table->softDeletes(); $table->rememberToken(); $table->timestamps(); $table->morphs('taggable');",
    )]);
    has_columns(
        &index,
        &[
            "id",
            "uuid",
            "ulid",
            "ip_address",
            "mac_address",
            "deleted_at",
            "remember_token",
            "created_at",
            "updated_at",
            "taggable_type",
            "taggable_id",
        ],
        &["taggable"],
    );
}

#[test]
fn foreign_ids_for_models_and_added_columns_take_their_names() {
    let index = migrated(&[&create(
        "items",
        r"$table->foreignIdFor(\App\Models\User::class);
          $table->foreignIdFor(\App\Models\Post::class, 'article');
          $table->addColumn('string', 'label');",
    )]);
    has_columns(&index, &["user_id", "article", "label"], &["post_id"]);
}

#[test]
fn method_names_ignore_case() {
    let index = migrated(&[&create(
        "items",
        "$table->STRING('a'); $table->biginteger('b'); $table->SoftDeletes();",
    )]);
    assert_eq!(items(&index, &["a", "b"]), [STRING, INT]);
    has_columns(&index, &["deleted_at"], &[]);
}

#[test]
fn migrations_apply_in_the_order_of_file_names() {
    let first = migration(&create(
        "items",
        "$table->string('a'); $table->string('b');",
    ));
    let second = migration(&alter(
        "items",
        "$table->dropColumn('a'); $table->string('c');",
    ));
    let third = migration(&alter(
        "items",
        "$table->string('a2'); $table->renameColumn('c', 'd');",
    ));
    // 索引には、逆の順に入れる。
    let index = index(&[
        ("database/migrations/2026_03_01_000000_third.php", &third),
        ("database/migrations/2026_02_01_000000_second.php", &second),
        ("database/migrations/2026_01_01_000001_first.php", &first),
    ]);
    has_columns(&index, &["a2", "b", "d"], &["a", "c"]);
}

#[test]
fn down_is_not_read() {
    let up = create("items", "$table->string('a');");
    let source = migration_with(
        "public function down(): void { Schema::drop('items'); Schema::create('items', fn (Blueprint $t) => $t->string('z')); }",
        &up,
    );
    let index = index(&[("database/migrations/2026_02_01_000000_a.php", &source)]);
    has_columns(&index, &["a"], &["z"]);
}

#[test]
fn only_migration_classes_are_read() {
    let named = format!(
        r"use Illuminate\Database\Migrations\Migration; use Illuminate\Support\Facades\Schema;
        class CreateItems extends Migration {{ public function up() {{ {} }} }}",
        create("items", "$table->string('a');")
    );
    let other = format!(
        "class Seeder {{ public function up() {{ {} }} }}",
        alter("items", "$table->string('b');")
    );
    let anonymous = format!(
        "return new class {{ public function up() {{ {} }} }};",
        alter("items", "$table->string('c');")
    );
    let index = index(&[
        ("database/migrations/2026_02_01_000000_a.php", &named),
        ("database/migrations/2026_02_01_000001_b.php", &other),
        ("database/migrations/2026_02_01_000002_c.php", &anonymous),
    ]);
    has_columns(&index, &["a"], &["b", "c"]);
}

#[test]
fn the_innermost_migrations_having_the_table_are_used() {
    let outer = migration(&format!(
        "{} {}",
        create("items", "$table->string('outer');"),
        create("things", "$table->string('shared');")
    ));
    let inner = migration(&create("items", "$table->integer('inner');"));
    let sibling = migration(&alter("items", "$table->string('sibling');"));
    let model = r"namespace Blog; class Item extends \Illuminate\Database\Eloquent\Model {}
        class Thing extends \Illuminate\Database\Eloquent\Model {}";
    let index = index(&[
        ("database/migrations/2026_02_01_000000_a.php", &outer),
        (
            "modules/blog/database/migrations/2026_01_01_000000_a.php",
            &inner,
        ),
        (
            "modules/shop/database/migrations/2026_03_01_000000_a.php",
            &sibling,
        ),
        ("modules/blog/src/Models.php", model),
    ]);
    let code = r"$i = new \Blog\Item; $t = new \Blog\Thing;
        show($i->inner, $i->outer, $i->sibling, $t->shared);";
    assert_eq!(shown(&index, code), [INT, MISSING, MISSING, STRING]);
    // 外側のモデルは、モジュールの表を使わない。
    assert_eq!(items(&index, &["outer", "inner"]), [STRING, MISSING]);
}

#[test]
fn tables_can_be_dropped_and_renamed() {
    for drop in ["Schema::drop('items');", "Schema::dropIfExists('items');"] {
        let again = create("items", "$table->string('b');");
        let index = migrated(&[&create("items", "$table->string('a');"), drop, &again]);
        assert_eq!(items(&index, &["a", "b"]), [MISSING, STRING], "{drop}");
    }
    let index = migrated(&[
        &create("drafts_of_items", "$table->string('a');"),
        "Schema::rename('drafts_of_items', 'items');",
    ]);
    assert_eq!(items(&index, &["a"]), [STRING]);
    let index = migrated(&[
        &create("items", "$table->string('a');"),
        "Schema::rename('items', 'old_items');",
    ]);
    assert_eq!(items(&index, &["a"]), [MISSING]);
}

#[test]
fn columns_can_be_dropped_from_the_schema() {
    let index = migrated(&[
        &create(
            "items",
            "$table->string('a'); $table->string('b'); $table->string('c');",
        ),
        "Schema::dropColumns('items', ['a']); Schema::dropColumns('items', 'b');",
    ]);
    assert_eq!(items(&index, &["a", "b", "c"]), [MISSING, MISSING, STRING]);
}

#[test]
fn columns_are_dropped_in_every_form() {
    let index = migrated(&[
        &create(
            "items",
            "$table->string('a'); $table->string('b'); $table->string('c'); $table->string('d');
             $table->string('e'); $table->string('keep'); $table->timestamps(); $table->softDeletes();
             $table->rememberToken(); $table->morphs('taggable'); $table->foreignId('owner_id');",
        ),
        &alter(
            "items",
            "$table->dropColumn('a'); $table->dropColumn(['b', 'c']); $table->dropColumn('d', 'e');
             $table->dropTimestamps(); $table->dropSoftDeletes(); $table->dropRememberToken();
             $table->dropMorphs('taggable'); $table->dropConstrainedForeignId('owner_id');",
        ),
    ]);
    has_columns(
        &index,
        &["keep"],
        &[
            "a",
            "b",
            "c",
            "d",
            "e",
            "created_at",
            "updated_at",
            "deleted_at",
            "remember_token",
            "taggable_type",
            "taggable_id",
            "owner_id",
        ],
    );
}

#[test]
fn changes_replace_types_and_after_adds_columns() {
    let index = migrated(&[
        &create("items", "$table->string('a'); $table->integer('b');"),
        &alter(
            "items",
            "$table->integer('a')->change(); $table->text('b')->nullable()->change();
             $table->after('a', function (Blueprint $table) { $table->string('c'); });",
        ),
    ]);
    assert_eq!(items(&index, &["a", "b", "c"]), [INT, STRING, STRING]);
    has_columns(&index, &["a", "b", "c"], &[]);
}

#[test]
fn indexes_and_unknown_macros_are_ignored() {
    let index = migrated(&[&create(
        "items",
        "$table->string('a'); $table->index(['a'], 'i'); $table->unique('a'); $table->primary('a');
         $table->foreign('x')->references('id')->on('y'); $table->myMacro('z');
         $table->engine = 'InnoDB'; $table->string('b');",
    )]);
    has_columns(&index, &["a", "b"], &["i", "x", "z", "id"]);
}

#[test]
fn schema_is_reached_through_connections_and_wrappers() {
    let ups = [
        "Schema::connection('x')->create('items', function (Blueprint $table) { $table->string('a'); });",
        "$schema = Schema::connection('x'); $schema->create('items', function (Blueprint $table) { $table->string('a'); });",
        "Schema::withoutForeignKeyConstraints(function () { Schema::create('items', function (Blueprint $table) { $table->string('a'); }); });",
        "DB::transaction(function () { Schema::create('items', function (Blueprint $table) { $table->string('a'); }); });",
    ];
    for up in ups {
        assert_eq!(items(&migrated(&[up]), &["a"]), [STRING], "{up}");
    }
}

#[test]
fn callbacks_run_depending_on_the_columns() {
    let index = migrated(&[
        &create("items", "$table->string('a');"),
        "Schema::whenTableHasColumn('items', 'a', function (Blueprint $table) { $table->string('b'); });
         Schema::whenTableHasColumn('items', 'none', function (Blueprint $table) { $table->string('c'); });
         Schema::whenTableDoesntHaveColumn('items', 'none', function (Blueprint $table) { $table->string('d'); });
         Schema::whenTableDoesntHaveColumn('items', 'a', function (Blueprint $table) { $table->string('e'); });",
    ]);
    has_columns(&index, &["a", "b", "d"], &["c", "e"]);
}

#[test]
fn literal_values_are_followed() {
    let members =
        "const TABLE = 'items'; const A = 'from_constant'; protected $column = 'from_property';";
    let up = r#"$name = 'from_variable'; $prefix = 'pre';
        Schema::create(self::TABLE, function (Blueprint $table) use ($name, $prefix) {
            $table->string($name); $table->string(self::A); $table->string($this->column);
            $table->string($prefix . '_joined'); $table->string("{$prefix}_braced"); $table->string("in_$prefix");
        });"#;
    let source = migration_with(members, up);
    let index = index(&[("database/migrations/2026_02_01_000000_a.php", &source)]);
    has_columns(
        &index,
        &[
            "from_variable",
            "from_constant",
            "from_property",
            "pre_joined",
            "pre_braced",
            "in_pre",
        ],
        &[],
    );
}

#[test]
fn loops_over_literal_arrays_are_unrolled() {
    let index = migrated(&[&create(
        "items",
        r#"foreach (['a', 'b'] as $name) { $table->string($name); }
           foreach (['c' => 'integer', 'd' => 'text'] as $name => $type) { $table->{$type}($name); }
           foreach ([['e', 'integer'], ['f', 'string']] as [$name, $type]) { $table->{$type}($name); }
           foreach (['g' => 1] as $key => $unused) { $table->string("{$key}_id"); }"#,
    )]);
    assert_eq!(
        items(&index, &["a", "b", "c", "d", "e", "f", "g_id"]),
        [STRING, STRING, INT, STRING, INT, STRING, STRING]
    );
}

#[test]
fn only_operations_with_unknown_values_are_skipped() {
    let index = migrated(&[
        &create(
            "items",
            "$table->string('a'); $table->string(config('x')); $table->{config('y')}('z'); $table->string('b');
             foreach (config('list') as $name) { $table->string($name); } $table->string('c');",
        ),
        "Schema::create(config('t'), function (Blueprint $table) { $table->string('w'); });
         Schema::table('items', function (Blueprint $table) { $table->string('d'); });",
    ]);
    has_columns(&index, &["a", "b", "c", "d"], &["z", "w"]);
}

#[test]
fn conditions_about_the_schema_are_evaluated() {
    let yes = "Schema::hasTable('items')";
    let cases = [
        (yes, true),
        ("!Schema::hasTable('items')", false),
        ("Schema::hasColumn('items', 'a')", true),
        ("Schema::hasColumn('items', 'none')", false),
        ("Schema::hasColumns('items', ['a', 'b'])", true),
        ("Schema::hasColumns('items', ['a', 'none'])", false),
        (
            "Schema::hasTable('items') && Schema::hasTable('none')",
            false,
        ),
        (
            "Schema::hasTable('none') || Schema::hasTable('items')",
            true,
        ),
    ];
    for (condition, holds) in cases {
        let up = format!(
            "if ({condition}) {{ {} }} else {{ {} }}",
            alter("items", "$table->string('then');"),
            alter("items", "$table->string('otherwise');")
        );
        let index = migrated(&[
            &create("items", "$table->string('a'); $table->string('b');"),
            &up,
        ]);
        let expected = if holds {
            [STRING, MISSING]
        } else {
            [MISSING, STRING]
        };
        assert_eq!(
            items(&index, &["then", "otherwise"]),
            expected,
            "{condition}"
        );
    }
}

#[test]
fn elseif_and_early_returns_are_followed() {
    let up = format!(
        "if (Schema::hasTable('none')) {{ {} }} elseif (Schema::hasTable('items')) {{ {} }} else {{ {} }}
         if (Schema::hasColumn('items', 'a')) {{ return; }} {}",
        alter("items", "$table->string('b');"),
        alter("items", "$table->string('c');"),
        alter("items", "$table->string('d');"),
        alter("items", "$table->string('e');")
    );
    let index = migrated(&[&create("items", "$table->string('a');"), &up]);
    has_columns(&index, &["a", "c"], &["b", "d", "e"]);
}

#[test]
fn neither_branch_of_other_conditions_is_read() {
    let up = format!(
        "if (config('x')) {{ {} return; }} else {{ {} }} {}",
        alter("items", "$table->string('b');"),
        alter("items", "$table->string('c');"),
        alter("items", "$table->string('d');")
    );
    let index = migrated(&[&create("items", "$table->string('a');"), &up]);
    has_columns(&index, &["a", "d"], &["b", "c"]);
}

#[test]
fn returns_in_callbacks_do_not_end_up() {
    let up = format!(
        "{} {}",
        create("items", "$table->string('a'); return;"),
        alter("items", "$table->string('b');")
    );
    has_columns(&migrated(&[&up]), &["a", "b"], &[]);
}

#[test]
fn broken_migrations_do_not_hide_the_others() {
    let first = migration(&create("items", "$table->string('a');"));
    let last = migration(&alter("items", "$table->string('b');"));
    let unclosed = "return new class extends Migration { public function up() { Schema::table('items', function (";
    let index = index(&[
        ("database/migrations/2026_02_01_000000_a.php", &first),
        (
            "database/migrations/2026_02_01_000001_unclosed.php",
            unclosed,
        ),
        (
            "database/migrations/2026_02_01_000002_garbage.php",
            "}}} ((( $$ ->",
        ),
        ("database/migrations/2026_02_01_000003_empty.php", ""),
        ("database/migrations/2026_02_01_000004_z.php", &last),
    ]);
    has_columns(&index, &["a", "b"], &[]);
}

#[test]
fn table_names_follow_the_class_names() {
    let tables = [
        ("Category", "categories"),
        ("OrderStatus", "order_statuses"),
        ("Person", "people"),
        ("UserData", "user_data"),
    ];
    for (class, table) in tables {
        let index = migrated(&[&create(table, "$table->string('a');")]);
        let code = format!("class {class} extends Model {{}} show((new {class})->a);");
        assert_eq!(shown(&index, &code), [STRING], "{class}");
    }
}

#[test]
fn pivots_have_singular_table_names() {
    let index = migrated(&[
        &create("role_user", "$table->string('a');"),
        &create("role_users", "$table->integer('a');"),
    ]);
    let code = "class RoleUser extends Pivot {} show((new RoleUser)->a);";
    assert_eq!(shown(&index, code), [STRING]);
}

#[test]
fn tables_can_be_named() {
    let index = migrated(&[
        &create("things", "$table->string('a');"),
        &create("items", "$table->integer('a');"),
    ]);
    let cases = [
        "class Item extends Model { protected $table = 'things'; }",
        "#[Table('things')] class Item extends Model {}",
        "#[Table(name: 'things')] class Item extends Model {}",
        "class Base extends Model { protected $table = 'things'; } class Item extends Base {}",
    ];
    for classes in cases {
        let code = format!("{classes} show((new Item)->a);");
        assert_eq!(shown(&index, &code), [STRING], "{classes}");
    }
}

#[test]
fn unreadable_table_names_give_no_columns() {
    let index = migrated(&[&create("items", "$table->string('a');")]);
    let item = "class Item extends Model { protected $table = config('x'); }";
    assert_eq!(
        shown(&index, &format!("{item} show((new Item)->a);")),
        [MISSING]
    );
    let found = offered(&index, &format!("{item} (new Item)-><>"));
    assert!(!found.contains(&"a".to_owned()), "{found:?}");
}

#[test]
fn timestamps_are_dates_unless_disabled() {
    let index = migrated(&[&create("items", "$table->timestamps();")]);
    assert_eq!(items(&index, &["created_at", "updated_at"]), [CARBON; 2]);
    for classes in [
        "class Item extends Model { public $timestamps = false; }",
        "#[WithoutTimestamps] class Item extends Model {}",
    ] {
        let code = format!("{classes} $x = new Item; show($x->created_at, $x->updated_at);");
        assert_eq!(shown(&index, &code), [STRING; 2], "{classes}");
    }
}

#[test]
fn renamed_timestamps_are_dates() {
    let index = migrated(&[&create("items", "$table->timestamp('made_at');")]);
    let code =
        "class Item extends Model { const CREATED_AT = 'made_at'; } show((new Item)->made_at);";
    assert_eq!(shown(&index, code), [CARBON]);
}

#[test]
fn deleted_at_is_a_date_only_with_soft_deletes() {
    let index = migrated(&[&create("items", "$table->softDeletes();")]);
    assert_eq!(items(&index, &["deleted_at"]), [STRING]);
    let code = "class Item extends Model { use SoftDeletes; } show((new Item)->deleted_at);";
    assert_eq!(shown(&index, code), [CARBON]);
}

/// 列と同じ名前のアクセサー・casts・リレーションがあるモデル。
const OVERLAPPING: &str = "class Item extends Model {
    protected $casts = ['a' => 'int', 'b' => 'int'];
    function getAAttribute(): float {}
    /** @return Attribute<int, never> */ protected function c(): Attribute {}
    function d() { return $this->hasMany(self::class); }
}";

#[test]
fn accessors_and_casts_win_over_columns_and_columns_over_relations() {
    let index = migrated(&[&create(
        "items",
        "$table->string('a'); $table->string('b'); $table->string('c'); $table->string('d');",
    )]);
    let code = format!("{OVERLAPPING} $x = new Item; show($x->a, $x->b, $x->c, $x->d);");
    assert_eq!(shown(&index, &code), ["float", INT, "int", STRING]);
}

#[test]
fn accessors_of_unknown_types_still_hide_columns() {
    let index = migrated(&[&create("items", "$table->string('a');")]);
    let code =
        "class Item extends Model { protected function a(): Attribute {} } show((new Item)->a);";
    assert_eq!(shown(&index, code), [MISSING]);
}

#[test]
fn documented_properties_win_over_columns() {
    let index = migrated(&[&create("items", "$table->string('a');")]);
    let code = "/** @property int $a */ class Item extends Model {} show((new Item)->a);";
    assert_eq!(shown(&index, code), ["int"]);
}

#[test]
fn columns_are_offered_once() {
    let index = migrated(&[&create(
        "items",
        "$table->string('a'); $table->string('b'); $table->string('c'); $table->string('d');
         $table->string('e');",
    )]);
    let found = offered(&index, &format!("{OVERLAPPING} (new Item)-><>"));
    for name in ["a", "b", "c", "d", "e"] {
        let count = found.iter().filter(|label| *label == name).count();
        assert_eq!(count, 1, "{name}: {found:?}");
    }
}

#[test]
fn related_models_have_their_columns() {
    let index = migrated(&[&create("items", "$table->string('a');")]);
    let classes = "class Item extends Model {}
        class Owner extends Model { function item() { return $this->hasOne(Item::class); } }";
    let code = format!("{classes} show((new Owner)->item->a);");
    assert_eq!(shown(&index, &code), [STRING]);
    let found = offered(&index, &format!("{classes} (new Owner)->item-><>"));
    assert!(found.contains(&"a".to_owned()), "{found:?}");
}

#[test]
fn resources_have_the_columns_of_what_they_wrap() {
    let index = migrated(&[&create("items", "$table->string('a');")]);
    let resource = |body: &str| {
        format!(
            "class Item extends Model {{}}
             /** @mixin Item */ class R extends JsonResource {{ function f() {{ {body} }} }}"
        )
    };
    assert_eq!(shown(&index, &resource("show($this->a);")), [STRING]);
    let found = offered(&index, &resource("$this-><>"));
    assert!(found.contains(&"a".to_owned()), "{found:?}");
}

#[test]
fn replacing_and_removing_migrations_changes_the_answers() {
    let path = "database/migrations/2026_02_01_000000_step.php";
    let mut index = migrated(&[&create("items", "$table->string('a');")]);
    let old = index.clone();
    set(
        &mut index,
        path,
        &migration(&create("items", "$table->integer('b');")),
    );
    assert_eq!(items(&index, &["a", "b"]), [MISSING, INT]);
    assert_eq!(items(&old, &["a", "b"]), [STRING, MISSING]);
    let replaced = index.clone();
    index.remove(&root().join(path));
    assert_eq!(items(&index, &["a", "b"]), [MISSING, MISSING]);
    assert_eq!(items(&replaced, &["a", "b"]), [MISSING, INT]);
}
