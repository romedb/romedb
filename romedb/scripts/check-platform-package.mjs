// Installs the packages of one system with npm, as a user does, and runs them there.
// The C library of the archive is checked with Python.
// Usage: node check-platform-package.mjs FOLDER_WITH_PACKED_FILES
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const packed = path.resolve(process.argv[2]);
const bindings = fileURLToPath(new URL('../bindings/', import.meta.url));
const { version } = JSON.parse(fs.readFileSync(path.join(bindings, '../release.json'), 'utf8'));
const system = `${process.platform}-${process.arch}`;
const work = fs.mkdtempSync(path.join(os.tmpdir(), 'romedb-platform-'));
try {
  checkPackage();
  checkArchive();
  console.log(`RomeDB ${version} installs and runs on ${system}`);
} finally {
  fs.rmSync(work, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
}

function checkPackage() {
  const build = path.join(packed, `romedb-node-${system}-${version}.tgz`);
  const app = path.join(work, 'app');
  fs.mkdirSync(app);
  fs.writeFileSync(path.join(app, 'package.json'), JSON.stringify({
    name: 'app', private: true,
    dependencies: { '@romedb/node': `file:${packWithoutAddon('node')}` },
    overrides: { '@romedb/client': `file:${packWithoutAddon('client')}`, [`@romedb/node-${system}`]: `file:${build}` },
  }));
  npm(['install', '--no-audit', '--no-fund'], app);
  assert(!fs.existsSync(path.join(app, 'node_modules/@romedb/node/romedb.node')));
  fs.writeFileSync(path.join(app, 'app.cjs'), `
const assert = require('node:assert/strict');
const { Database, AsyncDatabase, Record } = require('@romedb/node');
const { openEmbedded } = require('@romedb/node/embedded-client');
const database = new Database('app.romedb');
database.execute('INSERT INTO posts DOCUMENT $doc', { $doc: { id: new Record('posts', 'p1'), title: 'Xin chào', visits: 1n } });
assert.deepEqual(database.execute('SELECT title, visits FROM posts').rows, [['Xin chào', 1n]]);
database.close();
openEmbedded({ path: 'embedded.romedb', create: true }).then(async client => {
  await client.writeAtomic([{ sql: "INSERT INTO posts DOCUMENT {title: 'Hello'}" }]);
  const { results } = await client.read([{ sql: 'SELECT title FROM posts' }]);
  assert.deepEqual(results[0].rows, [['Hello']]);
  await client.close();
});
`);
  execFileSync(process.execPath, ['app.cjs'], { cwd: app, stdio: 'inherit', timeout: 120000 });
}

function packWithoutAddon(name) {
  const source = path.join(work, `source-${name}`);
  fs.cpSync(path.join(bindings, name), source, {
    recursive: true, filter: file => !['node_modules', 'romedb.node'].includes(path.basename(file)),
  });
  npm(['pack', '--ignore-scripts', '--pack-destination', work], source);
  return path.join(work, `romedb-${name}-${version}.tgz`);
}

function checkArchive() {
  const folder = `romedb-${version}-${system}`;
  const windows = process.platform === 'win32';
  // On Windows, the tar of Git takes `D:` for the name of a computer. The system's own does not.
  const tar = windows ? path.join(process.env.SystemRoot, 'System32', 'tar.exe') : 'tar';
  execFileSync(tar, ['-xf', path.join(packed, folder + (windows ? '.zip' : '.tar.gz'))], { cwd: work });
  const command = path.join(work, folder, 'bin', windows ? 'romedb.exe' : 'romedb');
  const output = execFileSync(command, ['--version'], { encoding: 'utf8', timeout: 60000 });
  assert(output.includes(version), output);

  assert(fs.existsSync(path.join(work, folder, 'include/romedb.h')));
  const library = { win32: 'romedb_c.dll', darwin: 'libromedb_c.dylib', linux: 'libromedb_c.so' }[process.platform];
  execFileSync(windows ? 'python' : 'python3',
    [fileURLToPath(new URL('check-c-abi.py', import.meta.url)), path.join(work, folder, 'lib', library)],
    { stdio: 'inherit', timeout: 120000 });
}

function npm(args, cwd) {
  execFileSync('npm', args, { cwd, stdio: 'inherit', shell: process.platform === 'win32', timeout: 300000 });
}
