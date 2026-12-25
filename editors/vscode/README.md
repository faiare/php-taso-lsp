# PHP Taso LSP

A thin wrapper that runs [php-taso-lsp](https://github.com/faiare/php-taso-lsp), a language server
for PHP written in Rust, in Visual Studio Code. The server is included in the extension, and needs
neither PHP nor Node.js to be installed.

It provides hover, definitions, implementations, references, completion, signature help, rename,
updates when files are moved, diagnostics, code actions, symbols, semantic highlighting, inlay hints
and formatting, with support for Laravel, Blade, Symfony, Doctrine and PHPUnit. See the
[server's README](https://github.com/faiare/php-taso-lsp#readme) for details and limitations.

## Requirements

- macOS 11.0 or later, or Linux with glibc 2.34 or later, on arm64 or x86_64. There are no builds
  for Windows (other than in WSL) or Alpine Linux.
- Visual Studio Code 1.91 or later.
- Open the directory that contains `composer.json`, with its dependencies installed.

## Notes

- There are no settings.
- The PHP support built into Visual Studio Code also offers completion and hovers. To avoid
  duplicates, set `"php.suggest.basic": false`, or disable the built-in extension "PHP Language
  Features".
- Blade templates (`.blade.php`) are supported whether Visual Studio Code treats them as `php` or,
  with an extension that adds the language, as `blade`.

## Development

Node.js 22 or later is required. `package.sh` puts a bundle made by `tools/dist/build.sh` into a
`.vsix` file in `target/bundle`.

```sh
npm ci --ignore-scripts
../../tools/dist/build.sh aarch64-apple-darwin
./package.sh aarch64-apple-darwin
```

With the tag of a release, it downloads the bundle instead of using a local build, and checks it
against the `SHA256SUMS` of the release. The included executable is then identical to the released
one. This needs the GitHub CLI, and write access to the repository for a draft release. The `.vsix`
file is put in `target/bundle/<tag>`.

```sh
./package.sh aarch64-apple-darwin v0.3.2
```

The tests install the `.vsix` into a separate copy of Visual Studio Code, which is downloaded on the
first run, and use the features through the editor's API.

```sh
node test/run.mjs ../../target/bundle/php-taso-lsp-<version>-darwin-arm64.vsix  # on this machine
test/docker.sh                                                                 # Linux, in Docker
```

`test/docker.sh` builds the server and the extension in the container, and runs the tests on a
virtual display with the oldest supported version of Visual Studio Code and the latest one. With
`--release v0.3.2`, it tests the released bundle instead of building the server.
