// .vsix を入れた VS Code を起動し、その中で test/suite を動かす。
// 使い方: node test/run.mjs <.vsix> [VS Code の版]
import { downloadAndUnzipVSCode, resolveCliArgsFromVSCodeExecutablePath, runTests } from '@vscode/test-electron';
import { build } from 'esbuild';
import { execFileSync } from 'node:child_process';
import { cpSync, mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';

const [vsix, version = 'stable'] = process.argv.slice(2);
if (vsix === undefined) {
  throw new Error('.vsix を指定する');
}
const here = import.meta.dirname;
await build({
  entryPoints: [join(here, 'suite/*.ts')],
  outdir: join(here, 'dist'),
  format: 'cjs',
  platform: 'node',
  target: 'node20',
});

const vscodeExecutablePath = await downloadAndUnzipVSCode({
  version,
  cachePath: process.env.VSCODE_TEST_CACHE ?? join(here, '../.vscode-test'),
});

// macOS の既定の一時ディレクトリは長く、VS Code のソケットのパスの上限を超える。
const temporary = realpathSync(mkdtempSync(join(process.platform === 'darwin' ? '/tmp' : tmpdir(), 'taso-')));
try {
  const profile = [
    `--user-data-dir=${join(temporary, 'user')}`,
    `--extensions-dir=${join(temporary, 'extensions')}`,
  ];
  const [cli] = resolveCliArgsFromVSCodeExecutablePath(vscodeExecutablePath);
  execFileSync(cli, [...profile, '--install-extension', resolve(vsix)], { stdio: 'inherit' });

  // 開発中の拡張を指定しないと、テストを動かせない。試すのは入れた .vsix なので、中身は空にする。
  const host = join(temporary, 'host');
  mkdirSync(host);
  writeFileSync(
    join(host, 'package.json'),
    JSON.stringify({ name: 'host', publisher: 'test', version: '0.0.0', engines: { vscode: '*' } }),
  );
  const workspace = join(temporary, 'workspace');
  cpSync(join(here, 'workspace'), workspace, { recursive: true });

  await runTests({
    vscodeExecutablePath,
    extensionDevelopmentPath: host,
    extensionTestsPath: join(here, 'dist/index.js'),
    launchArgs: [workspace, ...profile, '--disable-gpu', '--skip-welcome', '--skip-release-notes'],
  });
} finally {
  rmSync(temporary, { recursive: true, force: true });
}
