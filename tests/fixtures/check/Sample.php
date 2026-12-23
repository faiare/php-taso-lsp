<?php

declare(strict_types=1);

/** 注釈を付けたサンプルのうち、フレームワークごとに違うもの。 */
abstract class Sample
{
    /** @param list<string> $directories 注釈を読むディレクトリ */
    public function __construct(
        /** ディレクトリの名前。フレームワークの知識が要る注釈の印にも使う。 */
        public readonly string $name,
        public readonly array $directories,
    ) {}

    /** アプリを起動し、すべての注釈を通るように動かす。 */
    abstract public function run(string $root): void;

    /**
     * メソッド `$method` を使うときの、フレームワークが決めた別の綴り。
     *
     * @return list<string>
     */
    public function spellings(string $method): array
    {
        return [];
    }

    /** 総称型の引数にあたる値。反復して確かめるものと、総称型でないものは null。 */
    public function argument(object $value): ?object
    {
        return null;
    }
}
