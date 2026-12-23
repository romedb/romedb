// Checks the agent skills in romedb/skills.
//   node romedb/scripts/check-skills.mjs [path of @romedb/node]
// Every ```romeql block runs on the engine. The blocks of one file share a new database, in
// order. A query must give rows, and no column that is always null. Every ```js block must
// parse. Each skill has a name, a description and links that lead to a file, and the versions
// that the skills name are one and the same.
import { execFileSync } from 'node:child_process';
import { existsSync, globSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import path from 'node:path';

const root = path.resolve(import.meta.dirname, '../skills');
const binding = path.resolve(process.argv[2] ?? path.join(import.meta.dirname, '../bindings/node'));
const { Database } = createRequire(import.meta.url)(binding);
const folder = mkdtempSync(path.join(tmpdir(), 'romedb-skills-'));
let failures = 0, statements = 0, snippets = 0;
const fail = message => { failures++; console.error(message); };
/** Splits at semicolons outside quotes. */
const split = source => source.replace(/^\s*--.*$/gm, '').match(/(?:'(?:[^']|'')*'|[^';])+/g)?.map(part => part.trim()).filter(Boolean) ?? [];

const files = globSync('**/*.md', { cwd: root }).sort();
const plugin = JSON.parse(readFileSync(path.join(root, '.claude-plugin/plugin.json'), 'utf8'));
files.forEach((file, number) => {
  const source = readFileSync(path.join(root, file), 'utf8');
  const db = new Database(path.join(folder, `${number}.romedb`));
  for (const [, code] of source.matchAll(/^```romeql\n([\s\S]*?)^```/gm)) for (const sql of split(code)) {
    statements++;
    try {
      const { columns, rows } = db.execute(sql);
      if (!/^(?:SELECT|WITH)\b/i.test(sql)) continue;
      if (!rows.length) fail(`${file}: no rows\n  ${sql}`);
      else columns.forEach((name, at) => { if (rows.every(row => row[at] === null)) fail(`${file}: ${name} is always null\n  ${sql}`); });
    } catch (error) { fail(`${file}: ${error.code} ${error.message}\n  ${sql}`); }
  }
  db.close();
  for (const [, code] of source.matchAll(/^```js\n([\s\S]*?)^```/gm)) {
    // `return` at the top level shows the body of a handler.
    const program = path.join(folder, 'snippet.mjs'), body = code.replace(/^return /gm, 'void ');
    writeFileSync(program, body);
    snippets++;
    try { execFileSync(process.execPath, ['--check', program], { stdio: 'pipe' }); } catch (error) { fail(`${file}: JavaScript\n${error.stderr}`); }
  }
  for (const [, href] of source.matchAll(/\]\((?!https?:)([^)#]+)/g)) if (!existsSync(path.join(root, path.dirname(file), href))) fail(`${file}: no file at ${href}`);
  for (const [, version] of source.matchAll(/Tested with RomeDB ([\d.]+\d)/g)) if (version !== plugin.version) fail(`${file}: names RomeDB ${version}, plugin.json ${plugin.version}`);
  if (path.basename(file) === 'SKILL.md') {
    const front = source.match(/^---\n([\s\S]*?)\n---\n/)?.[1] ?? '';
    if (front.match(/^name: (.+)$/m)?.[1] !== path.dirname(file)) fail(`${file}: name is not the name of the folder`);
    if (!((front.match(/^description: (.+)$/m)?.[1] ?? '').length > 40)) fail(`${file}: description is missing or too short`);
  }
});
rmSync(folder, { recursive: true, force: true });
console.log(`${files.length} files, ${statements} statements, ${snippets} JavaScript examples, ${failures} problems`);
process.exitCode = failures ? 1 : 0;
