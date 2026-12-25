import assert from 'node:assert/strict';
import { statSync } from 'node:fs';
import * as path from 'node:path';
import * as vscode from 'vscode';

const EXTENSION_ID = 'faiare.php-taso-lsp';

// 索引は非同期に作られるので、答えが揃うまで上限つきで尋ね直す。
async function waitFor<T>(
  description: string,
  probe: () => T | undefined | PromiseLike<T | undefined>,
): Promise<T> {
  const deadline = Date.now() + 20_000;
  let lastError: unknown;
  while (Date.now() < deadline) {
    try {
      const value = await probe();
      if (value !== undefined) {
        return value;
      }
    } catch (error) {
      lastError = error;
    }
    await new Promise((resolve) => setTimeout(resolve, 200));
  }
  assert.fail(`時間切れ: ${description}${lastError ? ` (${String(lastError)})` : ''}`);
}

function fileUri(relative: string): vscode.Uri {
  const folder = vscode.workspace.workspaceFolders?.[0];
  assert.ok(folder, 'ワークスペースのフォルダーが開かれていない');
  return vscode.Uri.joinPath(folder.uri, relative);
}

// 診断の取得は表示している文書に対して行われるので、開くだけでなく表示する。
async function show(uri: vscode.Uri): Promise<vscode.TextDocument> {
  const document = await vscode.workspace.openTextDocument(uri);
  await vscode.window.showTextDocument(document, { preview: false });
  return document;
}

function positionOf(document: vscode.TextDocument, needle: string, offset = 0): vscode.Position {
  const start = document.getText().indexOf(needle);
  assert.notEqual(start, -1, `${needle} が ${document.uri.toString()} にない`);
  return document.positionAt(start + offset);
}

async function hoverText(uri: vscode.Uri, position: vscode.Position): Promise<string> {
  const hovers = await vscode.commands.executeCommand<vscode.Hover[]>(
    'vscode.executeHoverProvider',
    uri,
    position,
  );
  return hovers
    .flatMap((hover) => hover.contents)
    .map((content) => (typeof content === 'string' ? content : content.value))
    .join('\n');
}

// `$latest` の型は、この文書には書いていない。別のファイルの `Catalog::latest` の宣言から決まる。
const SCRATCH = `<?php

$latest = (new \\App\\Catalog())->latest();
echo $latest->isbn;
`;

async function assertInfersBook(document: vscode.TextDocument): Promise<void> {
  const position = positionOf(document, 'echo $latest', 'echo $l'.length);
  await waitFor('推論した型のホバー', async () =>
    /\bBook\b/.test(await hoverText(document.uri, position)) ? true : undefined,
  );
}

describe('PHP Taso LSP 拡張', () => {
  afterEach(async () => {
    await vscode.commands.executeCommand('workbench.action.closeAllEditors');
  });

  it('PHP のファイルを開くと有効になり、実行できるサーバーを同梱している', async () => {
    const extension = vscode.extensions.getExtension(EXTENSION_ID);
    assert.ok(extension, `${EXTENSION_ID} がインストールされていない`);

    const document = await show(fileUri('src/Reader.php'));

    assert.equal(document.languageId, 'php');
    await waitFor('拡張の有効化', () => (extension.isActive ? true : undefined));
    const server = statSync(path.join(extension.extensionPath, 'server', 'php-taso-lsp'));
    assert.ok(server.isFile());
    assert.notEqual(server.mode & 0o111, 0, '実行権限がない');
  });

  it('定義への移動が、別のファイルの宣言の行を返す', async () => {
    const document = await show(fileUri('src/Reader.php'));
    const target = await vscode.workspace.openTextDocument(fileUri('src/Catalog.php'));
    const expectedLine = positionOf(target, 'function latest').line;

    const definition = await waitFor('定義', async () => {
      const found = await vscode.commands.executeCommand<
        (vscode.Location | vscode.LocationLink)[]
      >('vscode.executeDefinitionProvider', document.uri, positionOf(document, 'latest()', 1));
      return found.length > 0 ? found : undefined;
    });

    const places = definition.map((place) =>
      'targetUri' in place
        ? { uri: place.targetUri, range: place.targetSelectionRange ?? place.targetRange }
        : place,
    );
    assert.equal(places.length, 1);
    assert.ok(places[0].uri.path.endsWith('/src/Catalog.php'), places[0].uri.toString());
    assert.equal(places[0].range.start.line, expectedLine);
  });

  it('ホバーが、推論した型を返す', async () => {
    const document = await show(fileUri('src/Reader.php'));

    await assertInfersBook(document);
  });

  it('補完が、推論した型のメソッドを返す', async () => {
    const document = await show(fileUri('src/Reader.php'));
    // この名前はこの文書にないので、単語の補完では出ない。
    assert.ok(!document.getText().includes('describeShelf'));
    const position = positionOf(document, '$latest->isbn', '$latest->'.length);

    const item = await waitFor('メンバーの補完', async () => {
      const list = await vscode.commands.executeCommand<vscode.CompletionList>(
        'vscode.executeCompletionItemProvider',
        document.uri,
        position,
      );
      return list.items.find(
        ({ label }) => (typeof label === 'string' ? label : label.label) === 'describeShelf',
      );
    });

    assert.equal(item.kind, vscode.CompletionItemKind.Method);
  });

  it('引数の不足を診断する', async () => {
    const document = await show(fileUri('src/Checkout.php'));

    const errors = await waitFor('診断', () => {
      const found = vscode.languages
        .getDiagnostics(document.uri)
        .filter(({ severity }) => severity === vscode.DiagnosticSeverity.Error);
      return found.length > 0 ? found : undefined;
    });

    assert.deepEqual(
      errors.map(({ range }) => range.start.line),
      [positionOf(document, '$catalog->find();').line],
    );
  });

  it('整形が、PER-CS の形にする編集を返す', async () => {
    const document = await show(fileUri('src/Messy.php'));

    const edits = await waitFor('整形の編集', async () => {
      const found = await vscode.commands.executeCommand<vscode.TextEdit[] | undefined>(
        'vscode.executeFormatDocumentProvider',
        document.uri,
        { tabSize: 4, insertSpaces: true },
      );
      return found && found.length > 0 ? found : undefined;
    });

    // 文書は変えず、後ろの編集から順に文字列へ当てて確かめる。
    let formatted = document.getText();
    const ordered = [...edits].sort((a, b) => b.range.start.compareTo(a.range.start));
    for (const { range, newText } of ordered) {
      formatted =
        formatted.slice(0, document.offsetAt(range.start)) +
        newText +
        formatted.slice(document.offsetAt(range.end));
    }
    assert.ok(
      formatted.includes(
        "    public function greet(string $name): string\n    {\n        return 'hello ' . $name;\n    }\n",
      ),
      formatted,
    );
  });

  it('改名の編集が、宣言と呼び出しのある 2 つのファイルに及ぶ', async () => {
    const document = await show(fileUri('src/Shelf.php'));
    const client = await vscode.workspace.openTextDocument(fileUri('src/Librarian.php'));

    const entries = await waitFor('改名の編集', async () => {
      const edit = await vscode.commands.executeCommand<vscode.WorkspaceEdit>(
        'vscode.executeDocumentRenameProvider',
        document.uri,
        positionOf(document, 'shelve', 1),
        'store',
      );
      return edit.size >= 2 ? edit.entries() : undefined;
    });

    const changed = entries
      .flatMap(([uri, edits]) =>
        edits.map((edit) => ({
          file: path.basename(uri.fsPath),
          line: edit.range.start.line,
          text: edit.newText,
        })),
      )
      .sort((a, b) => a.file.localeCompare(b.file));
    assert.deepEqual(changed, [
      { file: 'Librarian.php', line: positionOf(client, 'shelve').line, text: 'store' },
      { file: 'Shelf.php', line: positionOf(document, 'shelve').line, text: 'store' },
    ]);
  });

  it('ファイルを移すと、名前空間と参照が書き換わる', async () => {
    const source = fileUri('src/Moving/Parcel.php');
    const destination = fileUri('src/Shipped/Parcel.php');
    const courier = await show(fileUri('src/Courier.php'));
    // 移す前に 1 度だけ尋ねられるので、索引ができてから移す。
    await waitFor('移すクラスの定義', async () => {
      const found = await vscode.commands.executeCommand<unknown[]>(
        'vscode.executeDefinitionProvider',
        courier.uri,
        positionOf(courier, 'Parcel $parcel', 1),
      );
      return found.length > 0 ? true : undefined;
    });

    const edit = new vscode.WorkspaceEdit();
    edit.renameFile(source, destination);
    assert.ok(await vscode.workspace.applyEdit(edit));

    await waitFor('参照の書き換え', () =>
      courier.getText().includes('use App\\Shipped\\Parcel;') ? true : undefined,
    );
    assert.ok(!courier.getText().includes('App\\Moving'));
    const moved = await vscode.workspace.openTextDocument(destination);
    assert.ok(moved.getText().includes('namespace App\\Shipped;'), moved.getText());
    await vscode.workspace.saveAll();
  });

  it('保存していない文書でも答える', async () => {
    const document = await vscode.workspace.openTextDocument({
      language: 'php',
      content: SCRATCH,
    });
    await vscode.window.showTextDocument(document);
    try {
      assert.equal(document.uri.scheme, 'untitled');
      await assertInfersBook(document);
    } finally {
      // 保存を尋ねる画面を残さない。
      await vscode.window.showTextDocument(document);
      await vscode.commands.executeCommand('workbench.action.revertAndCloseActiveEditor');
    }
  });

  it('file と untitled のほかのスキームの文書は、サーバーに渡さない', async () => {
    const registration = vscode.workspace.registerTextDocumentContentProvider('phpcopy', {
      provideTextDocumentContent: () => SCRATCH,
    });
    try {
      // 同じ内容のファイルでなら答えることを先に確かめ、黙る理由がスキームだけになるようにする。
      await assertInfersBook(await show(fileUri('src/Reader.php')));
      const document = await show(vscode.Uri.parse('phpcopy:/copy/Scratch.php'));
      assert.equal(document.languageId, 'php');

      const text = await hoverText(
        document.uri,
        positionOf(document, 'echo $latest', 'echo $l'.length),
      );

      assert.doesNotMatch(text, /\bBook\b/);
    } finally {
      registration.dispose();
    }
  });
});
