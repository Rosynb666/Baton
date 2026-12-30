// Loaded by node -e. Parse only, without resolving imports or running the snippet.
const ts = require(process.argv[1]);
const source = require('node:fs').readFileSync(process.argv[2], 'utf8');
const lang = process.argv[3];
// Plain snippets have no filename. If both parses report the same number
// of errors, a closing JSX tag should produce the JSX diagnostic.
const preferred = source.includes('</') || source.includes('/>') ? ['tsx', 'ts'] : ['ts', 'tsx'];
const kinds = lang === 'auto' ? preferred : [lang];
const attempts = kinds.map(kind => {
  const file = ts.createSourceFile('snippet.' + kind, source, ts.ScriptTarget.Latest, true,
    kind === 'tsx' ? ts.ScriptKind.TSX : ts.ScriptKind.TS);
  return { kind, errors: file.parseDiagnostics };
});
const { kind, errors } = attempts.sort((a, b) => a.errors.length - b.errors.length)[0];
if (errors.length) {
  for (const e of errors.slice(0, 12)) {
    const pos = e.file.getLineAndCharacterOfPosition(e.start ?? 0);
    console.error('TS' + e.code + ' (' + (pos.line + 1) + ',' + (pos.character + 1) + ') ' +
      ts.flattenDiagnosticMessageText(e.messageText, '\n'));
  }
  process.exitCode = 1;
} else {
  console.log('TypeScript ' + ts.version + ' · ' + kind.toUpperCase() + ' syntax checked');
}
