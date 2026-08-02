import { LanguageDescription, LanguageSupport, StreamLanguage } from '@codemirror/language';

/**
 * Code-fence grammars the editor can highlight.
 *
 * `@codemirror/language-data` ships ~128 of these. Importing its manifest puts
 * an `import()` for every one of them in the module graph, so all 128 grammars
 * are emitted into the app bundle — and inlined whole into the single-file
 * native editor bundle, which cannot lazy-load. Naming the grammars here
 * instead keeps the unlisted ones out of the build entirely.
 *
 * A fence in an unlisted language still renders as a code block; it just is not
 * syntax-coloured. Adding one back is a single entry.
 */

function legacy(load: () => Promise<{ [k: string]: unknown }>, exportName: string) {
  return () =>
    load().then((m) => new LanguageSupport(StreamLanguage.define(m[exportName] as never)));
}

export const codeFenceLanguages: LanguageDescription[] = [
  LanguageDescription.of({
    name: 'JavaScript',
    alias: ['ecmascript', 'js', 'node'],
    extensions: ['js', 'mjs', 'cjs'],
    load: () => import('@codemirror/lang-javascript').then((m) => m.javascript()),
  }),
  LanguageDescription.of({
    name: 'TypeScript',
    alias: ['ts'],
    extensions: ['ts', 'mts', 'cts'],
    load: () =>
      import('@codemirror/lang-javascript').then((m) => m.javascript({ typescript: true })),
  }),
  LanguageDescription.of({
    name: 'JSX',
    extensions: ['jsx'],
    load: () => import('@codemirror/lang-javascript').then((m) => m.javascript({ jsx: true })),
  }),
  LanguageDescription.of({
    name: 'TSX',
    extensions: ['tsx'],
    load: () =>
      import('@codemirror/lang-javascript').then((m) =>
        m.javascript({ jsx: true, typescript: true }),
      ),
  }),
  LanguageDescription.of({
    name: 'Python',
    alias: ['py'],
    extensions: ['BUILD', 'bzl', 'py', 'pyw'],
    filename: /^(BUCK|BUILD)$/,
    load: () => import('@codemirror/lang-python').then((m) => m.python()),
  }),
  LanguageDescription.of({
    name: 'Rust',
    alias: ['rs'],
    extensions: ['rs'],
    load: () => import('@codemirror/lang-rust').then((m) => m.rust()),
  }),
  LanguageDescription.of({
    name: 'Go',
    extensions: ['go'],
    load: () => import('@codemirror/lang-go').then((m) => m.go()),
  }),
  LanguageDescription.of({
    name: 'C',
    extensions: ['c', 'h', 'ino'],
    load: () => import('@codemirror/lang-cpp').then((m) => m.cpp()),
  }),
  LanguageDescription.of({
    name: 'C++',
    alias: ['cpp'],
    extensions: ['cpp', 'c++', 'cc', 'cxx', 'hpp', 'h++', 'hh', 'hxx'],
    load: () => import('@codemirror/lang-cpp').then((m) => m.cpp()),
  }),
  LanguageDescription.of({
    name: 'Java',
    extensions: ['java'],
    load: () => import('@codemirror/lang-java').then((m) => m.java()),
  }),
  LanguageDescription.of({
    name: 'PHP',
    extensions: ['php', 'php3', 'php4', 'php5', 'php7', 'phtml'],
    load: () => import('@codemirror/lang-php').then((m) => m.php()),
  }),
  LanguageDescription.of({
    name: 'HTML',
    alias: ['xhtml'],
    extensions: ['html', 'htm', 'handlebars', 'hbs'],
    load: () => import('@codemirror/lang-html').then((m) => m.html()),
  }),
  LanguageDescription.of({
    name: 'CSS',
    extensions: ['css'],
    load: () => import('@codemirror/lang-css').then((m) => m.css()),
  }),
  LanguageDescription.of({
    name: 'JSON',
    alias: ['json5', 'jsonc'],
    extensions: ['json', 'map'],
    load: () => import('@codemirror/lang-json').then((m) => m.json()),
  }),
  LanguageDescription.of({
    name: 'XML',
    alias: ['rss', 'wsdl', 'xsd'],
    extensions: ['xml', 'xsl', 'xsd', 'svg'],
    load: () => import('@codemirror/lang-xml').then((m) => m.xml()),
  }),
  LanguageDescription.of({
    name: 'SQL',
    load: () => import('@codemirror/lang-sql').then((m) => m.sql()),
  }),
  LanguageDescription.of({
    name: 'Markdown',
    extensions: ['md', 'markdown', 'mkd'],
    load: () => import('@codemirror/lang-markdown').then((m) => m.markdown()),
  }),
  LanguageDescription.of({
    name: 'YAML',
    alias: ['yml'],
    extensions: ['yaml', 'yml'],
    load: () => import('@codemirror/lang-yaml').then((m) => m.yaml()),
  }),
  LanguageDescription.of({
    name: 'Vue',
    extensions: ['vue'],
    load: () => import('@codemirror/lang-vue').then((m) => m.vue()),
  }),
  LanguageDescription.of({
    name: 'Shell',
    alias: ['bash', 'sh', 'zsh'],
    extensions: ['sh', 'ksh', 'bash'],
    filename: /^PKGBUILD$/,
    load: legacy(() => import('@codemirror/legacy-modes/mode/shell'), 'shell'),
  }),
  LanguageDescription.of({
    name: 'Ruby',
    alias: ['jruby', 'macruby', 'rake', 'rb'],
    extensions: ['rb'],
    load: legacy(() => import('@codemirror/legacy-modes/mode/ruby'), 'ruby'),
  }),
  LanguageDescription.of({
    name: 'Swift',
    extensions: ['swift'],
    load: legacy(() => import('@codemirror/legacy-modes/mode/swift'), 'swift'),
  }),
  LanguageDescription.of({
    name: 'Kotlin',
    extensions: ['kt', 'kts'],
    load: legacy(() => import('@codemirror/legacy-modes/mode/clike'), 'kotlin'),
  }),
  LanguageDescription.of({
    name: 'C#',
    alias: ['csharp', 'cs'],
    extensions: ['cs'],
    load: legacy(() => import('@codemirror/legacy-modes/mode/clike'), 'csharp'),
  }),
  LanguageDescription.of({
    name: 'Objective-C',
    alias: ['objective-c', 'objc'],
    extensions: ['m'],
    load: legacy(() => import('@codemirror/legacy-modes/mode/clike'), 'objectiveC'),
  }),
  LanguageDescription.of({
    name: 'Dockerfile',
    filename: /^Dockerfile$/,
    load: legacy(() => import('@codemirror/legacy-modes/mode/dockerfile'), 'dockerFile'),
  }),
  LanguageDescription.of({
    name: 'TOML',
    extensions: ['toml'],
    load: legacy(() => import('@codemirror/legacy-modes/mode/toml'), 'toml'),
  }),
  LanguageDescription.of({
    name: 'diff',
    extensions: ['diff', 'patch'],
    load: legacy(() => import('@codemirror/legacy-modes/mode/diff'), 'diff'),
  }),
  LanguageDescription.of({
    name: 'Lua',
    extensions: ['lua'],
    load: legacy(() => import('@codemirror/legacy-modes/mode/lua'), 'lua'),
  }),
  LanguageDescription.of({
    name: 'PowerShell',
    extensions: ['ps1', 'psd1', 'psm1'],
    load: legacy(() => import('@codemirror/legacy-modes/mode/powershell'), 'powerShell'),
  }),
  LanguageDescription.of({
    name: 'Haskell',
    extensions: ['hs'],
    load: legacy(() => import('@codemirror/legacy-modes/mode/haskell'), 'haskell'),
  }),
  LanguageDescription.of({
    name: 'Scala',
    extensions: ['scala'],
    load: legacy(() => import('@codemirror/legacy-modes/mode/clike'), 'scala'),
  }),
  LanguageDescription.of({
    name: 'R',
    extensions: ['r', 'R'],
    load: legacy(() => import('@codemirror/legacy-modes/mode/r'), 'r'),
  }),
  LanguageDescription.of({
    name: 'Perl',
    extensions: ['pl', 'pm'],
    load: legacy(() => import('@codemirror/legacy-modes/mode/perl'), 'perl'),
  }),
  LanguageDescription.of({
    name: 'Dart',
    extensions: ['dart'],
    load: legacy(() => import('@codemirror/legacy-modes/mode/clike'), 'dart'),
  }),
];
