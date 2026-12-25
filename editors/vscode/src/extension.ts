import type { ExtensionContext } from 'vscode';
import { LanguageClient } from 'vscode-languageclient/node';

let client: LanguageClient | undefined;

export async function activate(context: ExtensionContext): Promise<void> {
  client = new LanguageClient(
    'php-taso-lsp',
    'PHP Taso LSP',
    { command: context.asAbsolutePath('server/php-taso-lsp') },
    {
      // 差分の表示の `git:` などを渡すと、同じクラスが 2 つあることになる。
      documentSelector: ['file', 'untitled'].flatMap((scheme) =>
        ['php', 'blade'].map((language) => ({ scheme, language })),
      ),
    },
  );
  await client.start();
}

export async function deactivate(): Promise<void> {
  await client?.stop();
}
