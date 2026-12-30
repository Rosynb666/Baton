// Run with Node after npm ci in web. No registry access required.
const fs = require('node:fs');
const path = require('node:path');
const assert = require('node:assert/strict');
const web = path.resolve(__dirname, '..');
const read = (name) => fs.readFileSync(path.join(web, name), 'utf8');
const json = (name) => JSON.parse(read(name));
const lock = json('package-lock.json');
const app = json('package.json');
assert.deepEqual(app.dependencies, lock.packages[''].dependencies);
const groups = new Map();
const entries = Object.entries(lock.packages).filter(([dir, pkg]) => dir && !pkg.dev);
const counts = {};
for (const [dir, pkg] of entries) {
  const installed = json(dir + '/package.json');
  assert.equal(installed.version, pkg.version, dir);
  assert.equal(installed.license, pkg.license, dir);
  assert(dir.endsWith('node_modules/' + installed.name), dir);
  counts[pkg.license] = (counts[pkg.license] || 0) + 1;
  const files = fs.readdirSync(path.join(web, dir)).filter((f) =>
    /^(licen[sc]e|notice|copying|copyright)(?:$|[._-])/i.test(f)
  ).sort();
  assert(files.length, 'No license found in ' + dir);
  for (const file of files) {
    const text = read(dir + '/' + file);
    assert(text.trim().length > 0 && !text.includes('\uFFFD'), dir + '/' + file);
    const key = JSON.stringify([pkg.license, file, text]);
    const group = groups.get(key) || {license: pkg.license, source: file, text, packages: []};
    group.packages.push(installed.name + '@' + installed.version);
    groups.set(key, group);
  }
}
const lines = [
  'Baton Web ' + app.version + ' | Third-party notices',
  '',
  'This file covers the ' + entries.length + ' npm packages in the production dependency tree',
  'of web/package-lock.json, including transitive packages and type definitions.',
  'Each section reproduces the upstream file for the packages listed above it.',
  'Packages with identical license texts share a section.',
  '',
  'These notices apply only to the named third-party components.',
];
for (const group of groups.values()) {
  lines.push('', '='.repeat(72), '', ...group.packages.sort(),
    '', group.license + ' | ' + group.source, '', group.text);
}
const body = lines.join('\n');
const file = path.join(web, 'THIRD_PARTY_NOTICES.txt');
if (process.argv.includes('--check')) assert.equal(fs.readFileSync(file, 'utf8'), body);
else fs.writeFileSync(file, body);
console.log({packages: entries.length, counts, sections: groups.size});
