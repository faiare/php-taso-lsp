//! マイグレーションから分かる、Eloquent モデルの列。
//!
//! 索引はサンプルのもので、Laravel のソースは本物。そこに、マイグレーションと試すコードを足す。
//! サンプルの表（`users`・`posts`・`comments`）とは重ならない名前を使う。

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use mago_allocator::LocalArena;
use php_taso_lsp::completion::{Completion, ItemKind, complete};
use php_taso_lsp::index::{Index, summarize};
use php_taso_lsp::infer::{Observer, analyze};
use php_taso_lsp::parse::{Syntax, TextRange, parse};
use php_taso_lsp::project::{index_directory, summarize_file};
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
    assert_eq!(items(&index, &["a", "c", "user_id"]), [MISSING; 3]);
    assert_eq!(items(&index, &["b"]), ["?float"]);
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

/// `code` の `<>` の位置で、プロパティ `name` が出る回数。
fn offered_times(index: &Index, code: &str, name: &str) -> usize {
    let found = offered(index, code);
    found.iter().filter(|label| *label == name).count()
}

/// PHP は、見えないプロパティを読むと `__get` を呼ぶ。`Model` の `$hidden` は protected。
#[test]
fn columns_are_read_where_properties_are_not_visible() {
    let index = migrated(&[&create("items", "$table->string('hidden');")]);
    let item = "class Item extends Model {}";
    for read in [
        "show((new Item)->hidden);",
        "class Other { function f() { show((new Item)->hidden); } }",
    ] {
        assert_eq!(shown(&index, &format!("{item} {read}")), [STRING], "{read}");
        let code = format!(
            "{item} {}",
            read.replace("show((new Item)->hidden);", "(new Item)-><>")
        );
        assert_eq!(offered_times(&index, &code, "hidden"), 1, "{read}");
    }
    let resource = |body: &str| {
        format!(
            "{item} /** @mixin Item */ class R extends JsonResource {{ function f() {{ {body} }} }}"
        )
    };
    assert_eq!(shown(&index, &resource("show($this->hidden);")), [STRING]);
    assert_eq!(offered_times(&index, &resource("$this-><>"), "hidden"), 1);
}

#[test]
fn visible_properties_win_over_columns() {
    let index = migrated(&[&create("items", "$table->string('hidden');")]);
    let without = migrated(&[&create("items", "$table->string('a');")]);
    for code in [
        "class Item extends Model { function f() { show($this->hidden); <> } }",
        "class Item extends Model {}
         class Other extends Model { function f(Item $item) { show($item->hidden); <> } }",
        // PHP 8.4 以降は、宣言し直していても、共通の親の中からは読める。
        "class Item extends Model { /** @var list<string> */ protected $hidden = ['a']; }
         class Other extends Model { function f(Item $item) { show($item->hidden); <> } }",
    ] {
        let read = code.replace("<>", "");
        let found = shown(&index, &read);
        assert_eq!(found, shown(&without, &read), "{code}");
        assert_ne!(found, [STRING], "{code}");
        assert_ne!(found, [MISSING], "{code}");
        let receiver = if code.contains("Item $item") {
            "$item-><>"
        } else {
            "$this-><>"
        };
        let completed = code.replace("<>", receiver);
        assert_eq!(offered_times(&index, &completed, "hidden"), 1, "{code}");
    }
    // public なプロパティは、外からもプロパティ。
    let index = migrated(&[&create(
        "items",
        "$table->string('exists'); $table->string('timestamps');",
    )]);
    assert_eq!(items(&index, &["exists", "timestamps"]), ["bool"; 2]);
    has_columns(&index, &["exists", "timestamps"], &[]);
}

#[test]
fn invisible_properties_are_unknown_without_columns() {
    let index = migrated(&[&create("items", "$table->string('a');")]);
    assert_eq!(items(&index, &["hidden"]), [MISSING]);
    has_columns(&index, &["a"], &["hidden"]);
}

#[test]
fn documented_properties_and_casts_win_over_invisible_properties() {
    let with = migrated(&[&create("items", "$table->string('hidden');")]);
    let without = migrated(&[&create("items", "$table->string('a');")]);
    let documented = "/** @property int $hidden */ class Item extends Model {}";
    for index in [&with, &without] {
        let read = format!("{documented} show((new Item)->hidden);");
        assert_eq!(shown(index, &read), ["int"]);
        let code = format!("{documented} (new Item)-><>");
        assert_eq!(offered_times(index, &code, "hidden"), 1);
    }
    let code = "class Item extends Model { protected $casts = ['hidden' => 'int']; }
        show((new Item)->hidden);";
    assert_eq!(shown(&with, code), [INT]);
}

#[test]
fn private_properties_of_parents_leave_the_columns_to_children() {
    let index = migrated(&[&create("items", "$table->string('secret');")]);
    let base = "class Base extends Model { /** @var int */ private $secret;
        function own() { show($this->secret); } }";
    let code =
        format!("{base} class Item extends Base {{ function f() {{ show($this->secret); }} }}");
    assert_eq!(shown(&index, &code), ["int", STRING]);
    let code = format!("{base} class Item extends Base {{ function f() {{ $this-><> }} }}");
    assert_eq!(offered_times(&index, &code, "secret"), 1);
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

// ここから、`php artisan schema:dump` の書き出したファイル。

const DUMP: &str = "database/schema/mysql-schema.sql";

/// ファイル `path` を、その名前に合わせて読んで索引に入れる。
fn set_bytes(index: &mut Index, path: &str, source: &[u8]) {
    let path = root().join(path);
    let summary = summarize_file(&path, source).expect("要約できる");
    index.set(path, summary);
}

/// サンプルのアプリに、書き出した構造を足した索引。
fn dumped(sql: &str) -> Index {
    let mut index = SAMPLE.clone();
    set_bytes(&mut index, DUMP, sql.as_bytes());
    index
}

/// 書き出した構造に、名前を指定したマイグレーションを足す。
fn dumped_with(sql: &str, migrations: &[(&str, &str)]) -> Index {
    let mut index = dumped(sql);
    for (name, up) in migrations {
        let path = format!("database/migrations/{name}.php");
        set(&mut index, &path, &migration(up));
    }
    index
}

/// 表 `table` を使うモデルの、列 `name` の型。
fn column_of(index: &Index, table: &str, name: &str) -> String {
    let code = format!(
        "class Item extends Model {{ protected $table = '{table}'; }} show((new Item)->{name});"
    );
    shown(index, &code).remove(0)
}

/// 型の合併を、順によらず比べられる形にする。
fn parts(found: &str) -> BTreeSet<&str> {
    match found.strip_prefix('?') {
        Some(rest) => rest.split('|').chain(["null"]).collect(),
        None => found.split('|').collect(),
    }
}

#[test]
fn snapshots_give_nullable_types_to_columns() {
    let index = dumped(
        "CREATE TABLE `items` (
           `a` bigint unsigned NOT NULL, `b` int NOT NULL, `c` tinyint(1) NOT NULL,
           `d` smallint, `e` mediumint, `f` integer,
           `g` float, `h` double NOT NULL, `i` real, `j` double precision,
           `k` boolean NOT NULL,
           `l` varchar(255) NOT NULL, `m` character varying(10), `n` char(4), `o` text,
           `p` longtext, `q` enum('x','y'), `r` json, `s` jsonb, `t` uuid,
           `u` date, `v` datetime, `w` timestamp(0) without time zone, `x` time
         );",
    );
    for name in ["a", "b", "c", "d", "e", "f"] {
        assert_eq!(column_of(&index, "items", name), INT, "{name}");
    }
    for name in ["g", "h", "i", "j"] {
        assert_eq!(column_of(&index, "items", name), "?float", "{name}");
    }
    let boolean = column_of(&index, "items", "k");
    assert_eq!(parts(&boolean), BTreeSet::from(["bool", "int", "null"]));
    for name in [
        "l", "m", "n", "o", "p", "q", "r", "s", "t", "u", "v", "w", "x",
    ] {
        assert_eq!(column_of(&index, "items", name), STRING, "{name}");
    }
}

#[test]
fn snapshot_columns_of_uncertain_types_have_names_only() {
    let index = dumped(
        "CREATE TABLE public.items (
             a numeric(8,2), b decimal(8,2), c year, d blob, e bytea,
             f integer[], g character varying(255)[] DEFAULT '{}'::character varying[],
             h public.mood, i geometry, j integer
         );",
    );
    let unknown = ["a", "b", "c", "d", "e", "f", "g", "h", "i"];
    assert_eq!(items(&index, &unknown), [MISSING; 9]);
    assert_eq!(items(&index, &["j"]), [INT]);
    has_columns(&index, &unknown, &[]);
}

#[test]
fn timestamps_of_snapshots_are_dates() {
    let index = dumped(
        "CREATE TABLE `items` (`created_at` timestamp NULL DEFAULT NULL, `updated_at` timestamp NULL);",
    );
    assert_eq!(items(&index, &["created_at", "updated_at"]), [CARBON; 2]);
}

#[test]
fn constraints_and_indexes_of_snapshots_are_not_columns() {
    let index = dumped(
        "CREATE TABLE `items` (
           `a` int NOT NULL,
           `b` int NOT NULL,
           PRIMARY KEY (`a`),
           UNIQUE KEY `u_index` (`a`),
           KEY `k_index` (`a`,`b`),
           FULLTEXT KEY `f_index` (`b`),
           SPATIAL KEY `s_index` (`b`),
           CONSTRAINT `c_foreign` FOREIGN KEY (`b`) REFERENCES `others` (`id`) ON DELETE CASCADE,
           CHECK ((`a` > 0)),
           foreign key(\"b\") references \"others\"(\"id\")
         );
         CREATE INDEX later_index ON items (a);",
    );
    has_columns(
        &index,
        &["a", "b"],
        &[
            "PRIMARY",
            "primary",
            "KEY",
            "key",
            "UNIQUE",
            "FULLTEXT",
            "SPATIAL",
            "CONSTRAINT",
            "CHECK",
            "check",
            "foreign",
            "u_index",
            "k_index",
            "f_index",
            "s_index",
            "c_foreign",
            "later_index",
            "id",
        ],
    );
}

#[test]
fn columns_named_like_constraints_are_columns() {
    // `pg_dump` は、予約語でない名前を引用符で囲まない。予約語は囲む。
    let index = dumped(
        "CREATE TABLE public.items (
             key character varying(255),
             index integer,
             \"check\" text,
             \"primary\" text,
             \"unique\" text,
             \"constraint\" text,
             \"foreign\" text,
             CONSTRAINT items_check CHECK ((index > 0))
         );",
    );
    assert_eq!(items(&index, &["key", "index"]), [STRING, INT]);
    let names = [
        "key",
        "index",
        "check",
        "primary",
        "unique",
        "constraint",
        "foreign",
    ];
    has_columns(&index, &names, &["items_check"]);
}

#[test]
fn columns_named_with_unreserved_words_of_postgresql_are_columns() {
    // `EXCLUDE` は PostgreSQL の予約語でないので、`pg_dump` は列の名前を囲まない。
    let index = dumped(
        "CREATE TABLE public.items (
             id bigint NOT NULL,
             exclude boolean NOT NULL
         );",
    );
    has_columns(&index, &["id", "exclude"], &[]);
}

#[test]
fn punctuation_in_strings_and_comments_of_snapshots_is_ignored() {
    // MySQL（`/*!` がある）は、`\'` も引用符の中身。
    let mysql = r#"/*!40101 SET NAMES utf8mb4 */;
        -- CREATE TABLE `items` (`line_comment` int);
        /* ); CREATE TABLE `items` (`block_comment` int); */
        CREATE TABLE `items` (
          `a` varchar(9) DEFAULT 'x\'); , (' COMMENT 'y\\',
          `b` varchar(9) DEFAULT 'it''s; (, `z` int' COMMENT 'quoted \" ; )',
          -- ), `dashed` int
          `c` enum('a;','b,c','d)','(') /* , `inner` int ); */ NOT NULL,
          `d` int
        ) COMMENT='); CREATE TABLE `items` (`e` int);';"#;
    let index = dumped(mysql);
    has_columns(
        &index,
        &["a", "b", "c", "d"],
        &["z", "e", "dashed", "inner", "line_comment", "block_comment"],
    );
    assert_eq!(items(&index, &["d"]), [INT]);
    // 標準の文字列では、`\` に意味はない。
    let standard = r"CREATE TABLE public.items (
          a text DEFAULT 'C:\'::text,
          b text DEFAULT '--not a comment',
          c text DEFAULT '/* open',
          d integer DEFAULT 1
        );
        COMMENT ON COLUMN public.items.a IS 'x''; DROP TABLE items; (';
        CREATE TABLE public.others (e integer);";
    let index = dumped(standard);
    has_columns(&index, &["a", "b", "c", "d"], &["e"]);
    assert_eq!(column_of(&index, "others", "e"), INT);
}

#[test]
fn a_mysql_marker_inside_a_string_does_not_enable_escapes() {
    let index = dumped(
        r"CREATE TABLE public.items (
            a text DEFAULT '/*! keep */'::text,
            b text DEFAULT 'C:\'::text,
            c integer
        );",
    );
    has_columns(&index, &["a", "b", "c"], &[]);
}

/// 列 `id` の表と、記録された名前を `record` の形で書いたもの。
fn recorded(record: &str) -> String {
    format!("CREATE TABLE items (id integer, base text);\n{record}")
}

#[test]
fn recorded_migrations_are_skipped_and_the_others_are_layered() {
    let records = [
        "INSERT INTO `migrations` (`id`, `migration`, `batch`) VALUES (1,'2026_01_01_000000_a',1);
         INSERT INTO `migrations` (`id`, `migration`, `batch`) VALUES (2,'2026_01_03_000000_c',1);",
        "INSERT INTO migrations VALUES(1,'2026_01_01_000000_a',1);
         INSERT INTO migrations VALUES(2,'2026_01_03_000000_c',1);",
        "COPY public.migrations (id, migration, batch) FROM stdin;\n\
         1\t2026_01_01_000000_a\t1\n\
         2\t2026_01_03_000000_c\t1\n\
         \\.\n",
    ];
    for record in records {
        let index = dumped_with(
            &recorded(record),
            &[
                // 記録されたものは、もう適用しない。
                (
                    "2026_01_01_000000_a",
                    &create("items", "$table->string('again');"),
                ),
                // 記録されていないものは、記録されたものより前の名前でも適用する。
                (
                    "2026_01_02_000000_b",
                    &alter("items", "$table->integer('added');"),
                ),
                ("2026_01_03_000000_c", "Schema::drop('items');"),
                (
                    "2026_01_04_000000_d",
                    &alter("items", "$table->renameColumn('added', 'renamed');"),
                ),
            ],
        );
        assert_eq!(
            items(&index, &["id", "base", "renamed", "added", "again"]),
            [INT, STRING, INT, MISSING, MISSING],
            "{record}"
        );
    }
}

#[test]
fn tables_after_copied_rows_are_read() {
    let sql = recorded(
        "COPY public.migrations (id, migration, batch) FROM stdin;\n\
         1\t2026_01_01_000000_a\t1\n\
         \\.\n\
         CREATE TABLE public.others (after integer);\n",
    );
    assert_eq!(column_of(&dumped(&sql), "others", "after"), INT);
}

#[test]
fn migrations_change_the_tables_of_snapshots() {
    let sql = "CREATE TABLE items (a text, b text); CREATE TABLE gone (z text);
        CREATE TABLE before_rename (r text);";
    let condition = format!(
        "if (Schema::hasColumn('items', 'a')) {{ {} }}",
        alter("items", "$table->integer('c');")
    );
    let index = dumped_with(
        sql,
        &[
            (
                "2026_01_01_000000_a",
                &alter(
                    "items",
                    "$table->integer('b')->change(); $table->string('d');",
                ),
            ),
            ("2026_01_02_000000_b", &condition),
            (
                "2026_01_03_000000_c",
                "Schema::drop('gone'); Schema::rename('before_rename', 'after_rename');",
            ),
            (
                "2026_01_04_000000_d",
                &alter("items", "$table->dropColumn('a');"),
            ),
        ],
    );
    assert_eq!(
        items(&index, &["a", "b", "c", "d"]),
        [MISSING, INT, INT, STRING]
    );
    assert_eq!(column_of(&index, "gone", "z"), MISSING);
    assert_eq!(column_of(&index, "before_rename", "r"), MISSING);
    assert_eq!(column_of(&index, "after_rename", "r"), STRING);
}

#[test]
fn tables_of_other_schemas_are_found_by_both_names() {
    let index = dumped("CREATE TABLE audit.logs (a integer);");
    assert_eq!(column_of(&index, "audit.logs", "a"), INT);
    assert_eq!(column_of(&index, "logs", "a"), INT);
}

#[test]
fn public_tables_win_over_the_same_names_of_other_schemas() {
    let public = "CREATE TABLE public.logs (p integer);";
    let audit = "CREATE TABLE audit.logs (a integer);";
    for sql in [format!("{public}\n{audit}"), format!("{audit}\n{public}")] {
        let index = dumped(&sql);
        assert_eq!(column_of(&index, "logs", "p"), INT, "{sql}");
        assert_eq!(column_of(&index, "logs", "a"), MISSING, "{sql}");
        assert_eq!(column_of(&index, "audit.logs", "a"), INT, "{sql}");
    }
}

#[test]
fn short_names_shared_by_other_schemas_are_not_guessed() {
    let index = dumped("CREATE TABLE audit.logs (a integer); CREATE TABLE archive.logs (b text);");
    assert_eq!(column_of(&index, "audit.logs", "a"), INT);
    assert_eq!(column_of(&index, "archive.logs", "b"), STRING);
    assert_eq!(column_of(&index, "logs", "a"), MISSING);
    assert_eq!(column_of(&index, "logs", "b"), MISSING);
}

#[test]
fn only_snapshots_in_the_schema_directory_are_read() {
    let sql = b"CREATE TABLE items (a integer);";
    for path in [
        "database/schema/mysql-schema.sql",
        "database/schema/pgsql-schema.dump",
        "database/schema/my_connection-schema.sql",
    ] {
        let mut index = SAMPLE.clone();
        set_bytes(&mut index, path, sql);
        assert_eq!(items(&index, &["a"]), [INT], "{path}");
    }
    for path in [
        "database/schema/dump.sql",
        "database/schema/schema.sql",
        "database/mysql-schema.sql",
        "database/migrations/mysql-schema.sql",
        "schema/mysql-schema.sql",
        "database/schema/old/mysql-schema.sql",
    ] {
        let mut index = SAMPLE.clone();
        let path = root().join(path);
        if let Some(summary) = summarize_file(&path, sql) {
            index.set(path.clone(), summary);
        }
        assert_eq!(items(&index, &["a"]), [MISSING], "{}", path.display());
    }
}

#[test]
fn directories_are_indexed_with_their_snapshots() {
    let directory = Path::new(env!("CARGO_TARGET_TMPDIR")).join("columns/indexed");
    fs::remove_dir_all(&directory).ok();
    let files = [
        ("database/schema/mysql-schema.sql", "a"),
        ("modules/x/database/schema/pgsql-schema.dump", "b"),
        ("database/schema/other.sql", "c"),
    ];
    for (file, column) in files {
        let path = directory.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, format!("CREATE TABLE t_{column} ({column} integer);")).unwrap();
    }
    let found = index_directory(&directory).unwrap();
    let paths: BTreeSet<_> = found
        .paths()
        .filter_map(|path| path.strip_prefix(&directory).ok())
        .map(Path::to_owned)
        .collect();
    let expected = [
        "database/schema/mysql-schema.sql",
        "modules/x/database/schema/pgsql-schema.dump",
    ];
    assert_eq!(paths, expected.map(PathBuf::from).into());
}

/// 読めない構造があっても、マイグレーションの列は分かる。
fn migrated_beside(source: &[u8]) -> Index {
    let mut index = migrated(&[&create("kept", "$table->string('k');")]);
    set_bytes(&mut index, DUMP, source);
    assert_eq!(column_of(&index, "kept", "k"), STRING);
    index
}

#[test]
fn unreadable_snapshots_leave_the_migrations() {
    let sources: [&[u8]; 5] = [
        b"",
        b"PGDMP\x01\x0e\x00;CREATE TABLE items (a integer);",
        b"\x1f\x8b\x08\x00\x00\x00\x00\x00\xff\xfe\x00;(",
        b"\xff\xfeC\x00R\x00E\x00A\x00T\x00E\x00",
        b"CREATE TABLE items (a integer",
    ];
    for source in sources {
        let index = migrated_beside(source);
        assert_eq!(items(&index, &["a"]), [MISSING], "{source:?}");
    }
}

#[test]
fn broken_snapshots_do_not_panic() {
    let broken: [&[u8]; 14] = [
        b"'",
        b"\"",
        b"`",
        b"CREATE TABLE items (a text DEFAULT 'x",
        b"/*!x*/ CREATE TABLE items (a text DEFAULT 'x\\",
        b"/* open",
        b"-- open",
        b"$$ open",
        b"COPY public.migrations (id) FROM stdin;",
        b"CREATE TABLE ((((;",
        b"CREATE TABLE items );(;",
        b"(;);",
        b";;;;",
        b"CREATE TABLE \xff (\xfe \xfd);",
    ];
    let path = root().join(DUMP);
    for source in broken {
        assert!(summarize_file(&path, source).is_some(), "{source:?}");
    }
    // どこで切れても落ちない。
    for database in ["mysql", "pgsql", "sqlite"] {
        let source = fixture(&format!("database/schema/{database}-schema.sql"));
        for end in 0..source.len() {
            let found = summarize_file(&path, &source.as_bytes()[..end]);
            assert!(found.is_some(), "{database}: {end}");
        }
    }
}

#[test]
fn replacing_and_removing_snapshots_changes_the_answers() {
    let mut index = dumped("CREATE TABLE items (a text);");
    let old = index.clone();
    set_bytes(&mut index, DUMP, b"CREATE TABLE items (b integer);");
    assert_eq!(items(&index, &["a", "b"]), [MISSING, INT]);
    assert_eq!(items(&old, &["a", "b"]), [STRING, MISSING]);
    index.remove(&root().join(DUMP));
    assert_eq!(items(&index, &["a", "b"]), [MISSING, MISSING]);
}

#[test]
fn removing_a_snapshot_applies_the_recorded_migrations_again() {
    let sql = recorded("INSERT INTO migrations VALUES(1,'2026_01_01_000000_a',1);");
    let up = create("items", "$table->string('from_migration');");
    let mut index = dumped_with(&sql, &[("2026_01_01_000000_a", &up)]);
    has_columns(&index, &["base"], &["from_migration"]);
    index.remove(&root().join(DUMP));
    has_columns(&index, &["from_migration"], &["base"]);
}

/// `tests/fixtures/schema` の下のファイル。
fn fixture(path: &str) -> String {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/schema");
    fs::read_to_string(directory.join(path)).unwrap()
}

/// 本物のデータベースの、表ごとの列と値の型。
fn actual(database: &str) -> BTreeMap<String, BTreeMap<String, String>> {
    serde_json::from_str(&fixture(&format!("{database}.json"))).unwrap()
}

const MODELS: &str = r"namespace SchemaFixture;
    use Illuminate\Database\Eloquent\Model;
    class MigrationKind extends Model {}
    class Shop extends Model {}
    class Product extends Model {}
    class Nothing extends Model {}";

/// 架空のルート `/schema-<database>` に、モデルと `files` を置く。
fn fixture_index(database: &str, files: &[String]) -> Index {
    let mut index = SAMPLE.clone();
    let root = format!("/schema-{database}");
    set(&mut index, &format!("{root}/app/Models.php"), MODELS);
    for file in files {
        let path = PathBuf::from(format!("{root}/{file}"));
        let summary = summarize_file(&path, fixture(file).as_bytes()).unwrap();
        index.set(path, summary);
    }
    index
}

/// 列の名前がすべて出て、型の分かるものは実際の値の型を含むことを確かめる。型の分からない列を返す。
fn check_fixture(database: &str, index: &Index) -> BTreeSet<String> {
    let properties = |class: &str| -> BTreeSet<String> {
        let code = format!("(new \\SchemaFixture\\{class})-><>");
        offered(index, &code).into_iter().collect()
    };
    let inherited = properties("Nothing");
    let tables = actual(database);
    assert_eq!(tables.len(), 3);
    let mut unknown = BTreeSet::new();
    for (table, columns) in tables {
        let class = match table.as_str() {
            "migration_kinds" => "MigrationKind",
            "shops" => "Shop",
            "products" => "Product",
            other => panic!("知らない表 {other}"),
        };
        let found = properties(class);
        for column in columns.keys() {
            assert!(found.contains(column), "{database} {table}.{column} がない");
        }
        for name in found.difference(&inherited) {
            let is_column = columns.contains_key(name);
            assert!(is_column, "{database} {table}.{name} は列でない");
        }
        let values: Vec<_> = columns.keys().map(|name| format!("$x->{name}")).collect();
        let code = format!(
            "$x = new \\SchemaFixture\\{class}; show({});",
            values.join(", ")
        );
        let types = shown(index, &code);
        assert_eq!(types.len(), columns.len());
        for ((name, expected), found) in columns.iter().zip(types) {
            let at = format!("{database} {table}.{name}: {found}（実際は {expected}）");
            if name == "created_at" || name == "updated_at" {
                assert_eq!(found, CARBON, "{at}");
            } else if found == MISSING {
                unknown.insert(format!("{table}.{name}"));
            } else {
                assert!(parts(&found).contains(expected.as_str()), "{at}");
                assert!(parts(&found).contains("null"), "{at}");
            }
        }
    }
    unknown
}

/// `migration_kinds` の列の名前。
fn kinds(names: &[&str]) -> BTreeSet<String> {
    let names = names.iter().map(|name| format!("migration_kinds.{name}"));
    names.collect()
}

#[test]
fn real_snapshots_agree_with_their_databases() {
    let cases: [(&str, &[&str]); 3] = [
        ("mysql", &["binary", "decimal", "year"]),
        ("pgsql", &["binary", "decimal"]),
        ("sqlite", &["binary", "decimal"]),
    ];
    for (database, unknown) in cases {
        let file = format!("database/schema/{database}-schema.sql");
        let index = fixture_index(database, &[file]);
        let found = check_fixture(database, &index);
        assert_eq!(found, kinds(unknown), "{database}");
    }
}

#[test]
fn migrations_of_real_snapshots_agree_with_the_databases() {
    let files = [
        "2026_01_01_000000_create_samples",
        "2026_01_02_000000_create_shops",
        "2026_01_03_000000_change_shops",
    ]
    .map(|name| format!("database/migrations/{name}.php"));
    for database in ["mysql", "pgsql", "sqlite"] {
        let index = fixture_index(database, &files);
        let found = check_fixture(database, &index);
        assert_eq!(found, kinds(&["binary", "decimal", "year"]), "{database}");
    }
}

/// 印 `^` の位置の補完と、打ちかけの名前。
#[track_caller]
fn completed(index: &Index, code: &str) -> (Completion, String) {
    let mut index = index.clone();
    let marked = format!("<?php {HEAD}{code}");
    let offset = marked.find('^').expect("`^` がない");
    let source = marked.replacen('^', "", 1);
    set(&mut index, APP, &source["<?php ".len()..]);
    let found = complete(&index, Syntax::Php, &source, offset);
    let (start, end) = (found.range.start as usize, found.range.end as usize);
    let typed = source.get(start..end).unwrap_or_default().to_owned();
    if !found.items.is_empty() {
        assert_eq!(end, offset, "{code}");
    }
    (found, typed)
}

fn labels(index: &Index, code: &str) -> Vec<String> {
    let (found, _) = completed(index, code);
    found.items.into_iter().map(|item| item.label).collect()
}

/// `Item`（表は `items`）と、その関係の先の `Author`（表は `authors`）がある索引。
fn related() -> Index {
    let mut index = migrated(&[
        &create(
            "items",
            "$table->id(); $table->string('title'); $table->integer('price'); $table->foreignId('author_id');",
        ),
        &create(
            "authors",
            "$table->id(); $table->string('name'); $table->string('email');",
        ),
    ]);
    let models = r"namespace App;
        use Illuminate\Database\Eloquent\Model;
        class Item extends Model {
            protected $casts = ['flag' => 'bool'];
            public function getSlugAttribute(): string {}
            public function author() { return $this->belongsTo(Author::class); }
        }
        class Author extends Model {
            public function items() { return $this->hasMany(Item::class); }
        }
        class Lost extends Model {}";
    set(&mut index, "app/Related.php", models);
    index
}

const ITEMS: [&str; 4] = ["id", "title", "price", "author_id"];
const AUTHORS: [&str; 3] = ["id", "name", "email"];

/// どの `code` でも、`expected` がこの順に出る。
#[track_caller]
fn completes(index: &Index, expected: &[&str], codes: &[&str]) {
    for code in codes {
        assert_eq!(labels(index, code), expected, "{code}");
    }
}

#[test]
fn columns_in_strings_are_properties_with_types() {
    let index = related();
    let (found, typed) = completed(&index, "Item::where('^');");
    assert!(found.is_text);
    assert_eq!(typed, "");
    let items: Vec<_> = found
        .items
        .iter()
        .map(|item| (item.label.as_str(), item.detail.as_deref(), item.kind))
        .collect();
    let property = ItemKind::Property;
    assert_eq!(
        items,
        [
            ("id", Some(INT), property),
            ("title", Some(STRING), property),
            ("price", Some(INT), property),
            ("author_id", Some(INT), property),
        ]
    );
}

#[test]
fn only_the_typed_name_is_replaced() {
    let index = related();
    let cases = [
        ("Item::where('ti^');", "ti", "title"),
        ("Item::where(\"ti^\");", "ti", "title"),
        ("Item::where('ti^tle');", "ti", "title"),
        ("Item::query()->orderBy('pr^", "pr", "price"),
        ("Item::where('items.ti^');", "ti", "title"),
        ("Item::with('au^');", "au", "author"),
        ("Item::with('author:id,na^');", "na", "name"),
    ];
    for (code, prefix, label) in cases {
        let (found, typed) = completed(&index, code);
        assert!(found.is_text, "{code}");
        assert_eq!(typed, prefix, "{code}");
        let found: Vec<_> = found.items.iter().map(|item| &item.label).collect();
        assert_eq!(found, [label], "{code}");
    }
}

#[test]
fn methods_of_models_queries_and_relations_take_columns() {
    let index = related();
    completes(
        &index,
        &ITEMS,
        &[
            "Item::where('^');",
            "Item::query()->where('^');",
            "Item::query()->orWhere('^');",
            "Item::query()->whereIn('^', [1]);",
            "Item::query()->orderBy('^');",
            "Item::query()->orderBy('^",
            "Item::query()->latest('^');",
            "Item::query()->select('^');",
            "Item::query()->select('id', '^');",
            "Item::query()->select(['^']);",
            "Item::query()->groupBy('^');",
            "Item::query()->pluck('^');",
            "Item::query()->value('^');",
            "Item::find(1, '^');",
            "Item::find(1, ['^']);",
            "Item::where('id', 1)->orderBy('id')->where('^');",
            "Item::where(function ($q) { $q->where('^'); });",
            "Item::where(['^' => 1]);",
            "Item::where([['^', '=', 1]]);",
            "Item::where(\"^\");",
        ],
    );
    completes(
        &index,
        &AUTHORS,
        &[
            "(new Item)->author()->where('^');",
            "(new Item)->author()->orderBy('^",
        ],
    );
}

#[test]
fn keys_of_written_attributes_are_columns() {
    let index = related();
    completes(
        &index,
        &ITEMS,
        &[
            "Item::create(['^']);",
            "Item::create(['^' => 'x']);",
            "Item::create(['title' => 'x', '^']);",
            "(new Item)->update(['^']);",
            "(new Item)->fill(['^']);",
            "Item::firstOrCreate(['^']);",
            "Item::firstOrCreate(['title' => 'x'], ['^']);",
        ],
    );
    completes(&index, &AUTHORS, &["(new Item)->author->update(['^']);"]);
}

#[test]
fn values_are_not_columns() {
    let index = related();
    completes(
        &index,
        &[],
        &[
            "Item::create(['title' => '^']);",
            "(new Item)->update(['title' => '^']);",
            "Item::where('title', '^');",
            "Item::where('title', '=', '^');",
            "Item::where(['title' => '^']);",
        ],
    );
}

#[test]
fn values_and_operators_of_listed_conditions_are_not_columns() {
    let index = related();
    completes(
        &index,
        &[],
        &[
            "Item::where([['title', '=', '^']]);",
            "Item::where([['title', '^']]);",
            "Item::where([['title', '^', 'x']]);",
        ],
    );
}

#[test]
fn only_the_tables_of_the_models_qualify_columns() {
    let index = related();
    completes(&index, &ITEMS, &["Item::where('items.^');"]);
    completes(&index, &[], &["Item::where('authors.^');"]);
}

#[test]
fn relations_are_completed_where_they_are_loaded() {
    let index = related();
    completes(
        &index,
        &["author"],
        &[
            "Item::with('^');",
            "Item::with(['^']);",
            "(new Item)->load('^');",
            "Item::has('^');",
        ],
    );
    completes(&index, &["items"], &["Item::with('author.^');"]);
    completes(&index, &AUTHORS, &["Item::with('author:^');"]);
    let (_, typed) = completed(&index, "Item::with('author:id,na^');");
    assert_eq!(typed, "na");
}

#[test]
fn values_read_from_models_have_every_kind_of_attribute() {
    let index = related();
    for code in [
        "Item::all()->pluck('^');",
        "Item::all()->where('^');",
        "(new Item)->only(['^']);",
    ] {
        let found = labels(&index, code);
        for name in ITEMS.iter().chain(&["author", "slug", "flag"]) {
            let count = found.iter().filter(|label| *label == name).count();
            assert_eq!(count, 1, "{code}: {name}: {found:?}");
        }
    }
    let found = labels(&index, "Item::all()->sortBy('author.^');");
    for name in AUTHORS.iter().chain(&["items"]) {
        assert!(found.iter().any(|label| label == name), "{name}: {found:?}");
    }
    assert!(!found.iter().any(|label| label == "title"), "{found:?}");
}

#[test]
fn properties_of_models_name_columns_and_relations() {
    let index = related();
    let class = |members: &str| {
        format!("class Item2 extends Model {{ protected $table = 'items'; {members} }}")
    };
    for members in [
        "protected $fillable = ['^'];",
        "protected $guarded = ['^'];",
        "protected $casts = ['^' => 'int'];",
        "protected function casts(): array { return ['^' => 'int']; }",
    ] {
        assert_eq!(labels(&index, &class(members)), ITEMS, "{members}");
    }
    let members = "protected $with = ['^'];
        public function owner() { return $this->belongsTo(Author::class); }";
    assert_eq!(labels(&index, &class(members)), ["owner"]);
}

#[test]
fn other_strings_have_no_columns() {
    let index = related();
    completes(
        &index,
        &[],
        &[
            "foo('^');",
            r"\DB::table('items')->where('^');",
            "class Repo { public function where($column) {} } (new Repo)->where('^');",
            "Lost::where('^');",
            "Lost::create(['^']);",
        ],
    );
}
