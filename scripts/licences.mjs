// Prints the licence texts of everything that ends up in the site's WebAssembly files.
import { execFileSync } from 'node:child_process';
import { existsSync, readdirSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';

const run = (program, ...args) => execFileSync(program, args, { encoding: 'utf8', maxBuffer: 1 << 28 }).trim();
const target = 'wasm32-unknown-unknown';
const metadata = JSON.parse(run('cargo', 'metadata', '--format-version', '1', '--filter-platform', target));
const used = new Set(run('cargo', 'tree', '-p', 'volumetric-player', '-p', 'volumetric-bake', '--target', target, '-e', 'normal', '--prefix', 'none', '--no-dedupe')
  .split('\n').filter(line => !line.includes('(proc-macro)')).map(line => line.split(' ').slice(0, 2).join(' ')));
const packages = metadata.packages.filter(p => p.source && used.has(`${p.name} v${p.version}`))
  .sort((a, b) => a.name.localeCompare(b.name));

const texts = new Map(); // from a licence text to the names it covers
const add = (text, name) => {
  const key = text.replace(/\r/g, '').trim();
  texts.set(key, [...(texts.get(key) ?? []), name]);
};
const missing = [];
for (const p of packages) {
  const folder = dirname(p.manifest_path), name = `${p.name} ${p.version}`;
  const files = readdirSync(folder).filter(f => /^(licen[cs]e|copying|notice|copyright)/i.test(f) && !/\.(rs|html)$/.test(f));
  let found = 0;
  for (const f of files) {
    try { add(readFileSync(join(folder, f), 'utf8'), name); found++; } catch { /* a folder */ }
  }
  if (!found) missing.push(`${name} (${p.license}), by ${p.authors.join(', ') || 'its contributors'}, ${p.repository}`);
}
// This C library is inside the meshopt crate, with its licence at the end of the header.
const meshopt = packages.find(p => p.name === 'meshopt');
const header = readFileSync(join(dirname(meshopt.manifest_path), 'vendor/src/meshoptimizer.h'), 'utf8');
add(header.slice(header.lastIndexOf('/**')).replace(/^\/\*\*|^ \*\/?/gm, ''), 'meshoptimizer');
// The Rust standard library.
const rust = join(run('rustc', '--print', 'sysroot'), 'share/doc/rust');
for (const f of ['LICENSE-MIT', 'LICENSE-APACHE', 'licenses/MIT.txt', 'licenses/Apache-2.0.txt']) {
  if (existsSync(join(rust, f))) add(readFileSync(join(rust, f), 'utf8'), 'the Rust standard library');
}

console.log('Volumetric Player is under the MIT licence:\n');
console.log(readFileSync('LICENSE', 'utf8').trim());
console.log('\nIts WebAssembly files contain the following software.');
if (missing.length) console.log(`\nWithout a licence file of their own:\n${missing.map(m => `- ${m}`).join('\n')}`);
for (const [text, names] of texts) console.log(`\n${'='.repeat(80)}\n${names.join(', ')}\n${'='.repeat(80)}\n\n${text}`);
