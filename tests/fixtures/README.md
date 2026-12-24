# フィクスチャ

- `phpactor/`: Phpactor のテスト（`phpactor/README.md`）。`eval_expected.php` と `eval_expected.tsv` は、その一部の期待値。
- `laravel/`: 自作の小さな Laravel のアプリ。定義・参照・型の正解を、コードの下のコメントに書いてある。
- `symfony/`: 同じ形の、小さな Symfony のアプリ。Laravel のサンプルにない PHP の書き方（交差型、プロパティフック、トレイトの別名、ジェネレーター、無名クラスなど）を中心にする。
- `pint/`: Pint の Blade の整形のテスト（`pint/README.md`）。
- `check/`: 2 つのサンプルに共通の検査。サンプルごとの動かし方は `check_laravel.php` と `check_symfony.php` に置く。

## 準備と検査

```sh
composer install --working-dir=tests/fixtures/laravel
php tests/fixtures/check_laravel.php
composer install --working-dir=tests/fixtures/symfony
php tests/fixtures/check_symfony.php
```

`vendor/` はリポジトリに入れず、`composer.lock` で版を固定する。

## 正解の書き方

印（`^`）は、すぐ上のコードの名前を指す。印を書けない左端の名前は、`//` をその名前の列に置いて `<-` と書く。注釈を付ける行は ASCII だけにする。

```php
$post = Post::find($id);
// <- type(laravel): App\Models\Post|null
//            ^^^^ def(laravel): Illuminate\Database\Eloquent\Builder::find
```

| 種類 | 意味 |
|---|---|
| `def: 記号` | 定義の場所。トレイトのメンバーは、使う側でなくトレイトの名前で書く |
| `def: @印` | 同じファイルの `mark: 印` を付けた変数か、無名クラスのメンバー |
| `decl: 記号` | ここがその宣言 |
| `maybe: 記号` | 持ち主の型が分からず、その記号かもしれない。定義として断定せず、改名では利用者に知らせる |
| `none` | PHP の宣言がない（列の名前、名前空間など）か、ここの書き方で表せない（ほかのファイルの引数を指す、名前付き引数）。同じ綴りの別の記号を答えたら誤り |
| `type: 型` | その位置での変数の型。リテラルは値の型（`3` なら `int`）で、`list<T>` は `array<int, T>` で書く。ほかの要素の子である型は、合併型に並べない |

`(laravel)` は、Laravel の決まり（ファサード、スコープ、リレーションのプロパティ、Builder への転送、ルートの文字列など）を知らないと分からないもの。手前の式にその知識が要るものも含む。`(symfony)` も同じで、イベントを受けるメソッドの名前や、Doctrine に渡すプロパティの名前の文字列など。docblock の総称型を読めば分かるものには付けない。

トレイトのメソッドに `as` で付けた別名の呼び出しは、もとのメソッドを `def` とする。

`decl` を付けた名前は、大文字と小文字を区別せず、同じ綴りの名前と文字列のすべてに注釈を付ける。`def` がその記号のものを集めれば、参照の正解になる。

## 検査で分かること

- 印の位置、`decl` を付けた名前の注釈の漏れ。
- 書いた記号が、実際にそのクラスやトレイトで宣言されていること。
- アプリを動かしたときの変数の値が、書いた型に合うこと。合併型は、どの要素も一度は現れること。ジェネレーターは、最初の要素だけを確かめる。

式の途中の呼び出しが書いた記号に行き着くこと（親と子の両方が宣言しているときに、どちらかを取り違えていないこと）と、型が広すぎないことは確かめられない。書くときに、もとのコードで確かめる。

正解は人が決める。言語サーバーの出力から作らない。
