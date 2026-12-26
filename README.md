# php-taso-lsp

A language server for PHP, written in Rust. It speaks the
[Language Server Protocol](https://microsoft.github.io/language-server-protocol/) 3.18 over
standard input and output, and needs neither PHP nor Node.js at run time.

It is developed as the PHP language server of Taso Code, an IDE. It contains no Taso Code-specific
extensions to the protocol, so other LSP clients can use it too.

## Features

| Feature | LSP method | Notes |
|---|---|---|
| Hover | `textDocument/hover` | Inferred types and docblock descriptions |
| Go to definition | `textDocument/definition` | |
| Go to implementation | `textDocument/implementation` | Classes and methods |
| Find references | `textDocument/references` | |
| Highlight | `textDocument/documentHighlight` | |
| Completion | `textDocument/completion`, `completionItem/resolve` | Adds `use` statements when needed |
| Signature help | `textDocument/signatureHelp` | |
| Rename | `textDocument/rename`, `prepareRename` | Reports the places it could not resolve and left unchanged |
| File moves | `workspace/willRenameFiles` | Updates the namespace, the class name and references, following PSR-4 |
| Diagnostics | `textDocument/diagnostic` | Pull model only; see [below](#diagnostics) |
| Code actions | `textDocument/codeAction` | Import a name, remove unused imports, add unimplemented methods |
| Document symbols | `textDocument/documentSymbol` | |
| Workspace symbols | `workspace/symbol` | |
| Semantic tokens | `textDocument/semanticTokens/full`, `range` | Names only; keywords and literals are left to the editor |
| Inlay hints | `textDocument/inlayHint` | Parameter names and undeclared return types |
| Formatting | `textDocument/formatting`, `rangeFormatting` | See [below](#formatting) |

Several workspace folders and unsaved documents (such as `untitled:` URIs) are supported.

### Type inference

Types come from declarations, docblocks (including generics, conditional types and the `@phpstan-`
and `@psalm-` tags) and from evaluating function bodies: narrowing by conditions, assignments,
closures, and return types that are not declared. Declarations of the PHP standard library and its
bundled extensions are embedded in the executable, up to PHP 8.6.

When a type cannot be determined, the server does not guess by matching names. For example, a
rename does not touch a method call on an unknown type, but reports it.

### Frameworks

Framework rules are active when the framework is among the indexed files.

- **Laravel**: facades, Eloquent scopes, relations, accessors and casts, forwarding from models to
  the query builder, API resources, and route actions. The names of views, config entries, routes,
  translations, environment variables and `<x-…>` components can be completed and followed to
  their definitions.
- **Eloquent columns**: the columns of a model are read from the application's schema dump
  (`php artisan schema:dump` for MySQL, MariaDB, PostgreSQL or SQLite) and its migrations, without
  connecting to a database. They are completed as properties and in strings such as `where('…')`,
  `create(['…' => …])` and `with('author:…')`, together with the names of relations. Hovers and
  definitions work in both places; a column without an accessor or `@property` leads to its model.
- **Blade**: templates are analyzed as PHP. Variables passed from `view()` calls and components
  keep their types.
- **Symfony and Doctrine**: repositories and entities, property names in strings, event
  subscribers, forms, and method names in attributes.
- **PHPUnit**: method names in attributes such as `#[DataProvider]`.

### Diagnostics

A diagnostic is reported only when the code is certain to be wrong:

- syntax errors (the first one in a file)
- undefined classes, functions, constants, methods, properties, class constants and variables
- missing arguments and unknown named arguments
- argument and return types that PHP would reject
- views that do not exist (Laravel)
- unused imports

Undefined classes, functions and constants are reported only if the dependencies have been
installed with Composer. Files in `vendor` and Blade templates are not checked.

### Formatting

The layout is produced by [`mago-formatter`](https://github.com/carthage-software/mago), with a
preset equivalent to the defaults of Pint in Laravel projects, and PER-CS elsewhere. Configuration
files such as `pint.json` are not read.

Blade templates, and PHP files that are mostly HTML, are laid out by this server itself, following
the style of Pint's Blade formatting with lines of up to 120 columns. HTML, directives, attributes,
CSS in `<style>` and the PHP inside are formatted.

- JavaScript is only re-indented, and Tailwind classes are not sorted.
- After formatting, the result is read again. If anything but the layout has changed, no edits are
  returned.
- PHP files whose HTML is inside functions or classes, and files that output XML or plain text, keep
  that part as written.
- As in Pint, templates in `resources/views/emails` and `resources/views/mail`, and `Envoy.blade.php`,
  are not formatted.

## Installation

Download an archive from the [releases](https://github.com/faiare/php-taso-lsp/releases).

| Archive | Platform |
|---|---|
| `aarch64-apple-darwin` | macOS 11.0 or later (Apple silicon) |
| `x86_64-apple-darwin` | macOS 11.0 or later (Intel) |
| `aarch64-unknown-linux-gnu` | Linux with glibc 2.34 or later (arm64) |
| `x86_64-unknown-linux-gnu` | Linux with glibc 2.34 or later (x86_64) |

There are no Windows builds. The macOS executables are not notarized by Apple.

To check a download, put `SHA256SUMS` next to it. The second command uses the GitHub CLI to verify
that the archive was built by this repository's GitHub Actions workflow.

```sh
shasum -a 256 --ignore-missing -c SHA256SUMS
gh attestation verify php-taso-lsp-*.tar.gz --repo faiare/php-taso-lsp
```

Then unpack it and put `php-taso-lsp` in a directory on your `PATH`.

### Building from source

Rust 1.100 or later is required.

```sh
git clone https://github.com/faiare/php-taso-lsp
cd php-taso-lsp
cargo build --locked --profile dist
```

The executable is `target/dist/php-taso-lsp`.

## Usage

Configure your editor to start `php-taso-lsp` for PHP files, with the directory that contains
`composer.json` as the workspace folder. There are no command-line options and no settings.

For example, in Neovim 0.11 or later:

```lua
vim.lsp.config('php_taso_lsp', {
  cmd = { 'php-taso-lsp' },
  filetypes = { 'php', 'blade' },
  root_markers = { 'composer.json', '.git' },
})
vim.lsp.enable('php_taso_lsp')
```

For Visual Studio Code, there is an extension in [`editors/vscode`](editors/vscode) that includes the
server. It is not published yet, and has to be built from source.

Notes for client configuration:

- Install the dependencies with Composer first. The server reads `vendor` to learn about them.
- The index is kept in memory and rebuilt at every start. Nothing is written to the
  project. Declarations of the standard library are written to the system's temporary directory when
  they are opened.
- Changes made outside the editor are picked up through `workspace/didChangeWatchedFiles`.
- Files are recognized by the extension `.php` (`.blade.php` for Blade). For documents that are not
  on disk, the language ID (`php` or `blade`) decides.

## Measurements

Measured with version 0.2.0 on an Apple M5 (10 cores, 24 GB of memory) with macOS 27.3.1, using the
two sample applications in `tests/fixtures`, with their dependencies installed and the files in the
operating system's cache.

| | Laravel 13.49 | Symfony 8.2 |
|---|---|---|
| PHP files, including `vendor` | 5,422 | 3,505 |
| Lines | 672,060 | 431,957 |
| Size | 21.6 MB | 14.7 MB |
| Process start to index ready | 102 ms | 80 ms |
| Resident memory after indexing | 55 MiB | 44 MiB |

Startup time and memory are medians of 10 starts. The response times below are medians of 200
requests each, measured by a client from sending the request to parsing the response, with
`PostController.php` and `BookController.php` open, respectively.

| Request | Laravel | Symfony |
|---|---|---|
| Hover | 0.10 ms | 0.11 ms |
| Definition | 0.11 ms | 0.11 ms |
| References to a method of the application | 0.45 ms | 0.24 ms |
| References to the framework's `JsonResponse` | 2.22 ms | 0.91 ms |
| Rename a method of the application | 0.43 ms | 0.23 ms |
| Edit, then member completion (100 times) | 6.03 ms (419 items) | 0.26 ms (34 items) |
| Diagnostics | 0.08 ms | 0.09 ms |
| Semantic tokens | 0.10 ms | 0.14 ms |
| Inlay hints | 0.08 ms | 0.09 ms |
| Document symbols | 0.04 ms | 0.05 ms |
| Workspace symbols (`Controller`) | 2.92 ms | 2.33 ms |
| Formatting | 0.17 ms | 0.29 ms |

These are small applications and small open files; times grow with the size of the open file and
the number of files that mention a name. The executable of version 0.4.2 is
6.8 MB (macOS, arm64).

To measure indexing and inference on your own code:

```sh
cargo run --release --example analyze -- path/to/project
```

## Limitations

- Messages, such as diagnostics and code action titles, are in Japanese when the primary language of
  the client's `locale` is `ja`, and in English otherwise. Logs on standard error are in English.
- Only `\n` ends a line. The specification also allows a lone `\r`.
- Files larger than 4 MB are not indexed. Files larger than 512 KB are not formatted.
- Space around a directive can change slightly in the output, because PHP removes a line break that
  directly follows `?>`. This is accounted for only after `<?= … ?>`.
- Laravel names that exist only at run time, such as config entries and routes added by packages,
  are not known.
- Columns changed by raw SQL in migrations, columns added by the migrations of packages, and
  database views are not known. Operations in a migration whose values cannot be determined are
  skipped. The types of columns always include `null`.
- Anonymous classes do not appear among implementations and workspace symbols.

## Development

The tests need PHP and Composer to install the sample applications, and the source of the PHP
declarations.

```sh
composer install --working-dir=tests/fixtures/laravel
composer install --working-dir=tests/fixtures/symfony
tools/stubs/fetch.sh
cargo test
```

The expected definitions, references and types in the sample applications are written by hand as
comments in their source. The server tests check every message against the official LSP 3.18 meta
model.

## License

[MIT](LICENSE). Parts of the type inference are ported from
[Phpactor](https://github.com/phpactor/phpactor), and parts of the Laravel support from
[Laravel LSP](https://github.com/laravel/lsp). The licenses of the included software are in
[`THIRD_PARTY_LICENSES`](THIRD_PARTY_LICENSES) and [`RUST_LICENSES`](RUST_LICENSES).
