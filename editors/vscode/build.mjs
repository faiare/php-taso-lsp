// 拡張を dist/ に束ね、束ねたパッケージのライセンスを dist/NODE_LICENSES に書き出す。
import { build } from 'esbuild';
import { readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

process.chdir(import.meta.dirname);

const { metafile } = await build({
  entryPoints: ['src/extension.ts'],
  outfile: 'dist/extension.js',
  bundle: true,
  minify: true,
  platform: 'node',
  target: 'node20',
  external: ['vscode'],
  metafile: true,
  plugins: [
    {
      // 既定の入り口は依存を埋め込み済みで、何が入ったかを metafile から知れない。
      name: 'minimatch-raw',
      setup({ onResolve, resolve }) {
        onResolve({ filter: /^minimatch$/ }, ({ importer, kind, resolveDir }) =>
          resolve('minimatch/raw', { importer, kind, resolveDir }),
        );
      },
    },
  ],
});

const directories = new Set(
  Object.keys(metafile.inputs)
    .map((path) => path.match(/^.*node_modules\/(?:@[^/]+\/)?[^/]+/)?.[0])
    .filter((directory) => directory !== undefined),
);
const rule = '='.repeat(80);
const sections = [...directories]
  .map((directory) => {
    const { name, version, license } = JSON.parse(readFileSync(join(directory, 'package.json'), 'utf8'));
    const file = readdirSync(directory).find((entry) => /^licen[cs]e/i.test(entry));
    if (file === undefined) {
      throw new Error(`${name} にライセンス文がない`);
    }
    const text = readFileSync(join(directory, file), 'utf8').replaceAll('\r\n', '\n').trim();
    return `${rule}\n${name} ${version}\nLicense: ${license}\n${rule}\n\n${text}\n`;
  })
  .sort();
writeFileSync(
  'dist/NODE_LICENSES',
  `dist/extension.js includes the packages below.\n\n${sections.join('\n')}`,
);
