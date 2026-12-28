import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { afterEach, describe, expect, it } from 'vitest';

import {
  DEFAULT_REPO_ROOT,
  checkReleaseVersionFiles,
  compareSemver,
  evaluateReleaseVersions,
  formatDevVersion,
  formatVersionReport,
  parseCargoPackageVersion,
  parseCargoWorkspacePackageVersion,
  parseCliOptions,
  parseGitDescribeOutput,
  parseSemver,
  parseTagVersion,
  resolveAppVersion,
  resolveDesktopAppVersion,
} from './check-release-version.mjs';
import { checkTauriParityFiles } from './check-tauri-parity.mjs';

const testDir = path.dirname(fileURLToPath(import.meta.url));
const scriptPath = path.resolve(testDir, 'check-release-version.mjs');
const desktopRoot = path.resolve(testDir, '..');

const tempDirs = [];

function createTempRepo(versions = {}, options = {}) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'release-version-test-'));
  tempDirs.push(root);

  const workspaceCargo = versions.workspaceCargo ?? '0.1.0';
  const desktopPkg = versions.desktopPkg ?? '0.1.0';
  const coreVersionLine = versions.coreVersionLine ?? 'version.workspace = true';
  const tauriCargoVersionLine = versions.tauriCargoVersionLine ?? 'version.workspace = true';
  const tauriConfLines = [
    '{',
    '  "productName": "AI Batch Rusty UI",',
    ...(versions.tauriConfVersion !== undefined
      ? [`  "version": "${versions.tauriConfVersion}",`]
      : []),
    '  "bundle": {',
    '    "targets": ["deb"]',
    '  }',
    '}',
    '',
  ];

  const write = (relPath, content) => {
    const target = path.join(root, relPath);
    fs.mkdirSync(path.dirname(target), { recursive: true });
    fs.writeFileSync(target, content, 'utf8');
  };

  write(
    'Cargo.toml',
    [
      '[workspace]',
      'members = ["crates/aibui-core", "apps/desktop/src-tauri"]',
      '',
      '[workspace.package]',
      `version = "${workspaceCargo}" # app-version`,
      'edition = "2024"',
      '',
    ].join('\n'),
  );
  write('apps/desktop/src-tauri/tauri.conf.json', tauriConfLines.join('\n'));
  write(
    'apps/desktop/src-tauri/Cargo.toml',
    `[package]\nname = "aibui-desktop"\n${tauriCargoVersionLine}\n`,
  );
  write(
    'crates/aibui-core/Cargo.toml',
    `[package]\nname = "aibui-core"\n${coreVersionLine}\n`,
  );
  write(
    'apps/desktop/package.json',
    JSON.stringify({ name: 'ai-batch-rusty-ui-desktop', version: desktopPkg }, null, 2) + '\n',
  );

  if (options.includeLockfiles) {
    write(
      'apps/desktop/package-lock.json',
      JSON.stringify(
        {
          name: 'ai-batch-rusty-ui-desktop',
          version: desktopPkg,
          lockfileVersion: 3,
          requires: true,
          packages: {
            '': {
              name: 'ai-batch-rusty-ui-desktop',
              version: desktopPkg,
              dependencies: {
                '@tauri-apps/api': '^2.1.0',
                '@tauri-apps/plugin-dialog': '^2.9.0',
              },
            },
            'node_modules/@tauri-apps/api': {
              version: '2.1.0',
            },
            'node_modules/@tauri-apps/plugin-dialog': {
              version: '2.9.0',
            },
          },
        },
        null,
        2,
      ) + '\n',
    );
    write(
      'Cargo.lock',
      [
        'version = 4',
        '',
        '[[package]]',
        'name = "aibui-core"',
        `version = "${workspaceCargo}"`,
        'dependencies = [',
        ' "serde",',
        ']',
        '',
        '[[package]]',
        'name = "aibui-desktop"',
        `version = "${workspaceCargo}"`,
        'dependencies = [',
        ' "aibui-core",',
        ' "tauri",',
        ' "tauri-plugin-dialog",',
        ']',
        '',
        '[[package]]',
        'name = "aibui-core"',
        'version = "0.1.0"',
        'source = "registry+https://github.com/rust-lang/crates.io-index"',
        '',
        '[[package]]',
        'name = "serde"',
        'version = "1.0.219"',
        'source = "registry+https://github.com/rust-lang/crates.io-index"',
        '',
        '[[package]]',
        'name = "tauri"',
        'version = "2.1.1"',
        'source = "registry+https://github.com/rust-lang/crates.io-index"',
        '',
        '[[package]]',
        'name = "tauri-plugin-dialog"',
        'version = "2.9.0"',
        'source = "registry+https://github.com/rust-lang/crates.io-index"',
        '',
      ].join('\n'),
    );
  }

  return root;
}

afterEach(() => {
  while (tempDirs.length > 0) {
    fs.rmSync(tempDirs.pop(), { recursive: true, force: true });
  }
});

describe('check-release-version', () => {
  it('parst CLI-Optionen inklusive Defaults, Gleichheitszeichen-Form und Fehlerfällen', () => {
    expect(parseCliOptions([])).toEqual({
      repoRoot: DEFAULT_REPO_ROOT,
      tag: null,
      syncTag: false,
      setVersion: null,
      githubOutputPath: null,
      githubStepSummaryPath: null,
    });

    expect(
      parseCliOptions([
        '--repo-root',
        'tmp/repo',
        '--tag=v1.2.3-rc.1',
        '--sync-tag',
        '--github-output',
        'tmp/out.txt',
        '--github-step-summary=tmp/summary.md',
      ]),
    ).toEqual({
      repoRoot: path.resolve('tmp/repo'),
      tag: 'v1.2.3-rc.1',
      syncTag: true,
      setVersion: null,
      githubOutputPath: path.resolve('tmp/out.txt'),
      githubStepSummaryPath: path.resolve('tmp/summary.md'),
    });

    expect(parseCliOptions(['--set-version', 'v0.2.0'])).toMatchObject({
      setVersion: 'v0.2.0',
      syncTag: false,
    });
    expect(parseCliOptions(['--set-version=0.2.0'])).toMatchObject({
      setVersion: '0.2.0',
      syncTag: false,
    });

    expect(() => parseCliOptions(['--tag'])).toThrow('Fehlender Wert für Option --tag');
    expect(() => parseCliOptions(['--repo-root='])).toThrow('Fehlender Wert für Option --repo-root');
    expect(() => parseCliOptions(['--set-version'])).toThrow(
      'Fehlender Wert für Option --set-version',
    );
    expect(() => parseCliOptions(['--github-output'])).toThrow(
      'Fehlender Wert für Option --github-output',
    );
    expect(() => parseCliOptions(['--github-step-summary='])).toThrow(
      'Fehlender Wert für Option --github-step-summary',
    );
    expect(() => parseCliOptions(['--sync-tag'])).toThrow('--sync-tag erfordert die Option --tag');
    expect(() => parseCliOptions(['--sync-tag', '--tag', 'v0.2.0', '--set-version', '0.2.0'])).toThrow(
      '--sync-tag und --set-version können nicht gleichzeitig verwendet werden',
    );
    expect(() => parseCliOptions(['--foo'])).toThrow('Unbekannte Option(en): --foo');
  });

  it('validiert strikte SemVer-Versionen inklusive Prerelease und Build-Metadaten', () => {
    expect(parseSemver('0.1.0')).toEqual({
      major: 0,
      minor: 1,
      patch: 0,
      prerelease: null,
      build: null,
      raw: '0.1.0',
    });
    expect(parseSemver('1.2.3-rc.1+build.4')).toEqual({
      major: 1,
      minor: 2,
      patch: 3,
      prerelease: 'rc.1',
      build: 'build.4',
      raw: '1.2.3-rc.1+build.4',
    });
    expect(parseSemver('01.0.0')).toBeNull();
    expect(parseSemver('1.2')).toBeNull();
    expect(parseSemver('v1.2.3')).toBeNull();
  });

  it('liest [package].version und [workspace.package].version und ignoriert andere Sektionen', () => {
    const content = [
      '# Kommentar',
      '[dependencies]',
      'version = "9.9.9"',
      '',
      '[package]',
      'name = "demo"',
      'version = "0.2.0" # inline',
      '',
      '[workspace.package]',
      'version = "0.3.0" # workspace',
      '',
      '[dev-dependencies]',
      'version = "8.8.8"',
    ].join('\n');

    expect(parseCargoPackageVersion(content, 'Cargo.toml')).toBe('0.2.0');
    expect(parseCargoWorkspacePackageVersion(content, 'Cargo.toml')).toBe('0.3.0');
    expect(() => parseCargoPackageVersion('[workspace]\nversion = "1.0.0"\n', 'Cargo.toml')).toThrow(
      'enthält kein Feld "version" im Abschnitt [package]',
    );
    expect(() =>
      parseCargoWorkspacePackageVersion('[package]\nversion = "1.0.0"\n', 'Cargo.toml'),
    ).toThrow('enthält kein Feld "version" im Abschnitt [workspace.package]');
  });

  it('parst Git-Tags mit und ohne refs/tags/-Präfix und weist ungültige Tags zurück', () => {
    expect(parseTagVersion('v0.1.0')).toMatchObject({ ok: true, tag: 'v0.1.0' });
    expect(parseTagVersion('refs/tags/v0.1.0-rc.1')).toMatchObject({
      ok: true,
      tag: 'v0.1.0-rc.1',
      semver: { prerelease: 'rc.1', raw: '0.1.0-rc.1' },
    });
    expect(parseTagVersion('0.1.0')).toMatchObject({ ok: false });
    expect(parseTagVersion('v0.1')).toMatchObject({ ok: false });
  });

  it('akzeptiert synchrone Manifeste und erkennt Manifest-, Vererbungs- sowie Tag-Abweichungen', () => {
    const repo = createTempRepo();
    const ok = checkReleaseVersionFiles({ repoRoot: repo, tag: 'v0.1.0' });
    expect(ok.ok).toBe(true);
    expect(ok.version).toBe('0.1.0');
    expect(ok.isPrerelease).toBe(false);
    expect(formatVersionReport(ok)).toContain('Release-Versionen OK: 0.1.0 (Stable)');

    const tableInheritRepo = createTempRepo({
      coreVersionLine: 'version = { workspace = true }',
    });
    expect(checkReleaseVersionFiles({ repoRoot: tableInheritRepo }).ok).toBe(true);

    const hardcodedMemberRepo = createTempRepo({ coreVersionLine: 'version = "0.1.0"' });
    const hardcodedMember = checkReleaseVersionFiles({ repoRoot: hardcodedMemberRepo });
    expect(hardcodedMember.ok).toBe(false);
    expect(hardcodedMember.violations[0]).toContain('version.workspace = true');

    const missingInheritRepo = createTempRepo({ tauriCargoVersionLine: 'edition = "2024"' });
    const missingInherit = checkReleaseVersionFiles({ repoRoot: missingInheritRepo });
    expect(missingInherit.ok).toBe(false);
    expect(missingInherit.violations[0]).toContain('version.workspace = true');

    const tauriConfVersionRepo = createTempRepo({ tauriConfVersion: '0.1.0' });
    const tauriConfVersion = checkReleaseVersionFiles({ repoRoot: tauriConfVersionRepo });
    expect(tauriConfVersion.ok).toBe(false);
    expect(tauriConfVersion.violations[0]).toContain('darf kein eigenes Feld "version" setzen');

    const mismatchRepo = createTempRepo({ workspaceCargo: '0.2.0' });
    const mismatch = checkReleaseVersionFiles({ repoRoot: mismatchRepo });
    expect(mismatch.ok).toBe(false);
    expect(mismatch.violations[0]).toContain('Versionsabweichung zwischen Manifesten');

    const tagMismatch = checkReleaseVersionFiles({ repoRoot: repo, tag: 'v0.2.0' });
    expect(tagMismatch.ok).toBe(false);
    expect(tagMismatch.violations[0]).toContain('Tag-Abweichung');

    const invalid = evaluateReleaseVersions(
      [{ key: 'pkg', relPath: 'apps/desktop/package.json', version: 'not-semver' }],
      null,
    );
    expect(invalid.ok).toBe(false);
    expect(invalid.violations[0]).toContain('Ungültige SemVer-Version');
  });

  it('übernimmt per --sync-tag die Tag-Version in Manifeste und Lockfiles unter Erhalt der Formatierung', () => {
    const repo = createTempRepo({}, { includeLockfiles: true });
    const outFile = path.join(repo, 'github-output.txt');
    const summaryFile = path.join(repo, 'step-summary.md');

    const run = spawnSync(
      process.execPath,
      [
        scriptPath,
        '--repo-root',
        repo,
        '--tag',
        'v0.2.0',
        '--sync-tag',
        '--github-output',
        outFile,
        '--github-step-summary',
        summaryFile,
      ],
      { cwd: desktopRoot, encoding: 'utf8' },
    );

    expect(run.status).toBe(0);
    expect(run.stdout).toContain('Release-Versionen aus Git-Tag v0.2.0 übernommen: 0.2.0 (Stable');
    expect(run.stdout).toContain('Cargo.toml: 0.1.0 → 0.2.0');
    expect(run.stdout).toContain('apps/desktop/package.json: 0.1.0 → 0.2.0');
    expect(fs.readFileSync(outFile, 'utf8')).toBe('version=0.2.0\nis_prerelease=false\n');

    const summary = fs.readFileSync(summaryFile, 'utf8');
    expect(summary).toContain('## Release-Version');
    expect(summary).toContain('Aus Git-Tag `v0.2.0` übernommen');
    expect(summary).toContain('vorher in Manifesten: `0.1.0`');

    const rootCargoText = fs.readFileSync(path.join(repo, 'Cargo.toml'), 'utf8');
    expect(rootCargoText).toContain('version = "0.2.0" # app-version');

    const tauriConfText = fs.readFileSync(
      path.join(repo, 'apps/desktop/src-tauri/tauri.conf.json'),
      'utf8',
    );
    expect(tauriConfText).not.toContain('"version"');
    expect(tauriConfText).toContain('"targets": ["deb"]');

    const tauriCargoText = fs.readFileSync(
      path.join(repo, 'apps/desktop/src-tauri/Cargo.toml'),
      'utf8',
    );
    expect(tauriCargoText).toContain('version.workspace = true');

    const pkgLock = JSON.parse(
      fs.readFileSync(path.join(repo, 'apps/desktop/package-lock.json'), 'utf8'),
    );
    expect(pkgLock.version).toBe('0.2.0');
    expect(pkgLock.packages[''].version).toBe('0.2.0');
    expect(pkgLock.packages['node_modules/@tauri-apps/api'].version).toBe('2.1.0');
    expect(pkgLock.packages['node_modules/@tauri-apps/plugin-dialog'].version).toBe('2.9.0');

    const cargoLockText = fs.readFileSync(path.join(repo, 'Cargo.lock'), 'utf8');
    expect(cargoLockText).toContain('name = "aibui-core"\nversion = "0.2.0"\ndependencies = [');
    expect(cargoLockText).toContain('name = "aibui-desktop"\nversion = "0.2.0"\ndependencies = [');
    expect(cargoLockText).toContain(
      'name = "aibui-core"\nversion = "0.1.0"\nsource = "registry+https://github.com/rust-lang/crates.io-index"',
    );
    expect(cargoLockText).toContain('name = "serde"\nversion = "1.0.219"');

    const parity = checkTauriParityFiles({
      cargoLockPath: path.join(repo, 'Cargo.lock'),
      packageLockPath: path.join(repo, 'apps/desktop/package-lock.json'),
    });
    expect(parity.ok).toBe(true);
  });

  it('ist bei --sync-tag idempotent, wenn Manifeste und Lockfiles bereits synchron sind', () => {
    const repo = createTempRepo(
      { workspaceCargo: '0.2.0', desktopPkg: '0.2.0' },
      { includeLockfiles: true },
    );
    const summaryFile = path.join(repo, 'step-summary.md');

    const run = spawnSync(
      process.execPath,
      [
        scriptPath,
        '--repo-root',
        repo,
        '--tag',
        'v0.2.0',
        '--sync-tag',
        '--github-step-summary',
        summaryFile,
      ],
      { cwd: desktopRoot, encoding: 'utf8' },
    );

    expect(run.status).toBe(0);
    expect(run.stdout).toContain('Release-Versionen OK: 0.2.0 (Stable)');
    expect(fs.readFileSync(summaryFile, 'utf8')).toContain(
      'Manifeste waren bereits synchron mit `v0.2.0`.',
    );
  });

  it('setzt bei --sync-tag mit Pre-Release-Tag is_prerelease=true', () => {
    const repo = createTempRepo({}, { includeLockfiles: true });
    const outFile = path.join(repo, 'github-output.txt');

    const run = spawnSync(
      process.execPath,
      [scriptPath, '--repo-root', repo, '--tag', 'v0.2.0-rc.1', '--sync-tag', '--github-output', outFile],
      { cwd: desktopRoot, encoding: 'utf8' },
    );

    expect(run.status).toBe(0);
    expect(run.stdout).toContain('0.2.0-rc.1 (Pre-Release');
    expect(fs.readFileSync(outFile, 'utf8')).toBe('version=0.2.0-rc.1\nis_prerelease=true\n');
  });

  it('lässt bei --sync-tag mit ungültigem Tag alle Dateien unverändert und schreibt Fehler-Summary', () => {
    const repo = createTempRepo({}, { includeLockfiles: true });
    const summaryFile = path.join(repo, 'step-summary.md');
    const beforePkg = fs.readFileSync(path.join(repo, 'apps/desktop/package.json'), 'utf8');
    const beforeCargo = fs.readFileSync(path.join(repo, 'Cargo.toml'), 'utf8');

    const run = spawnSync(
      process.execPath,
      [
        scriptPath,
        '--repo-root',
        repo,
        '--tag',
        'v0.2.o',
        '--sync-tag',
        '--github-step-summary',
        summaryFile,
      ],
      { cwd: desktopRoot, encoding: 'utf8' },
    );

    expect(run.status).toBe(1);
    expect(run.stderr).toContain('Release-Versionsprüfung fehlgeschlagen:');
    expect(run.stderr).toContain('Ungültiges Release-Tag "v0.2.o"');
    expect(run.stderr).toContain('Es wurden keine Manifest-Dateien verändert.');
    expect(fs.readFileSync(path.join(repo, 'apps/desktop/package.json'), 'utf8')).toBe(beforePkg);
    expect(fs.readFileSync(path.join(repo, 'Cargo.toml'), 'utf8')).toBe(beforeCargo);

    const summary = fs.readFileSync(summaryFile, 'utf8');
    expect(summary).toContain('## Release-Versionsprüfung fehlgeschlagen');
    expect(summary).toContain('| Datei | Aktuelle Version |');
    expect(summary).toContain('`v0.2.0`');
  });

  it('aktualisiert mit --set-version sowohl mit als auch ohne führendes v', () => {
    const repo = createTempRepo({}, { includeLockfiles: true });

    const run1 = spawnSync(
      process.execPath,
      [scriptPath, '--repo-root', repo, '--set-version', '0.2.0'],
      { cwd: desktopRoot, encoding: 'utf8' },
    );
    expect(run1.status).toBe(0);
    expect(run1.stdout).toContain('Release-Versionen gesetzt: 0.2.0 (Stable');
    expect(checkReleaseVersionFiles({ repoRoot: repo }).version).toBe('0.2.0');

    const run2 = spawnSync(
      process.execPath,
      [scriptPath, '--repo-root', repo, '--set-version', 'v0.3.0-beta.1'],
      { cwd: desktopRoot, encoding: 'utf8' },
    );
    expect(run2.status).toBe(0);
    expect(run2.stdout).toContain('Release-Versionen gesetzt: 0.3.0-beta.1 (Pre-Release');
    expect(checkReleaseVersionFiles({ repoRoot: repo }).version).toBe('0.3.0-beta.1');
  });

  it('gibt bei strikter Abweichung den version:set-Hinweis und eine Markdown-Tabelle aus', () => {
    const repo = createTempRepo({ workspaceCargo: '0.2.0' });
    const summaryFile = path.join(repo, 'step-summary.md');

    const run = spawnSync(
      process.execPath,
      [scriptPath, '--repo-root', repo, '--github-step-summary', summaryFile],
      { cwd: desktopRoot, encoding: 'utf8' },
    );

    expect(run.status).toBe(1);
    expect(run.stderr).toContain('npm run version:set --');

    const summary = fs.readFileSync(summaryFile, 'utf8');
    expect(summary).toContain('## Release-Versionsprüfung fehlgeschlagen');
    expect(summary).toContain('| `Cargo.toml` | `0.2.0` |');
    expect(summary).toContain('npm run version:set --');
  });

  it('schreibt version und is_prerelease korrekt in --github-output', () => {
    const repo = createTempRepo({
      workspaceCargo: '0.1.0-rc.1',
      desktopPkg: '0.1.0-rc.1',
    });
    const outFile = path.join(repo, 'github-output.txt');

    const run = spawnSync(
      process.execPath,
      [
        scriptPath,
        '--repo-root',
        repo,
        '--tag',
        'refs/tags/v0.1.0-rc.1',
        '--github-output',
        outFile,
      ],
      { cwd: desktopRoot, encoding: 'utf8' },
    );

    expect(run.status).toBe(0);
    expect(run.stdout).toContain('0.1.0-rc.1 (Pre-Release)');
    expect(fs.readFileSync(outFile, 'utf8')).toBe('version=0.1.0-rc.1\nis_prerelease=true\n');
  });

  it('vergleicht SemVer, parst git describe und leitet Dev-Versionen identisch zu Rust ab', () => {
    const cmp = (a, b) => compareSemver(parseSemver(a), parseSemver(b));
    expect(cmp('0.3.0', '0.3.0-rc.1')).toBeGreaterThan(0);
    expect(cmp('0.3.0-rc.2', '0.3.0-rc.10')).toBeLessThan(0);
    expect(cmp('0.3.0-1', '0.3.0-alpha')).toBeLessThan(0);
    expect(cmp('0.3.0-alpha', '0.3.0-alpha.1')).toBeLessThan(0);
    expect(cmp('0.3.0+build.1', '0.3.0+build.2')).toBe(0);

    expect(parseGitDescribeOutput('v0.3.0-0-g13dc2f5\n')).toEqual({
      semver: parseSemver('0.3.0'),
      distance: 0,
    });
    expect(parseGitDescribeOutput('v0.4.0-rc.1-11-gabcdef0')).toEqual({
      semver: parseSemver('0.4.0-rc.1'),
      distance: 11,
    });
    expect(parseGitDescribeOutput('0.3.0-0-g13dc2f5')).toBeNull();
    expect(parseGitDescribeOutput('v0.3.0-0-x13dc2f5')).toBeNull();
    expect(parseGitDescribeOutput('v0.3.0')).toBeNull();

    expect(formatDevVersion(parseSemver('0.3.0'))).toBe('0.3.0-dev');
    expect(formatDevVersion(parseSemver('0.4.0-rc.1'))).toBe('0.4.0-rc.1.dev');
    expect(formatDevVersion(parseSemver('0.4.0-dev'))).toBe('0.4.0-dev');
    expect(formatDevVersion(parseSemver('0.4.0-rc.1.dev'))).toBe('0.4.0-rc.1.dev');
    expect(formatDevVersion(parseSemver('0.4.0-rc.1-dev'))).toBe('0.4.0-rc.1-dev');

    expect(
      resolveAppVersion({
        envVersion: 'v1.2.3-rc.1',
        manifestVersion: '0.1.0',
        gitDescribe: 'v0.3.0-0-gabcdef0',
      }),
    ).toBe('1.2.3-rc.1');
    expect(
      resolveAppVersion({
        envVersion: 'ungueltig',
        manifestVersion: '0.1.0',
        gitDescribe: 'v0.3.0-0-gabcdef0',
      }),
    ).toBe('0.3.0');
    expect(
      resolveAppVersion({
        manifestVersion: '0.5.0',
        gitDescribe: 'v0.3.0-0-gabcdef0',
      }),
    ).toBe('0.3.0');
    expect(
      resolveAppVersion({
        manifestVersion: '0.1.0',
        gitDescribe: 'v0.3.0-11-g13dc2f5',
      }),
    ).toBe('0.3.0-dev');
    expect(
      resolveAppVersion({
        manifestVersion: '0.3.0',
        gitDescribe: 'v0.3.0-11-g13dc2f5',
      }),
    ).toBe('0.3.0-dev');
    expect(
      resolveAppVersion({
        manifestVersion: '0.5.0',
        gitDescribe: 'v0.3.0-11-g13dc2f5',
      }),
    ).toBe('0.5.0');
    expect(
      resolveAppVersion({
        manifestVersion: '0.1.0',
        gitDescribe: 'v0.4.0-rc.1-3-g13dc2f5',
      }),
    ).toBe('0.4.0-rc.1.dev');
    expect(resolveAppVersion({ manifestVersion: '0.1.0', gitDescribe: null })).toBe('0.1.0');
  });

  it('ermittelt resolveDesktopAppVersion aus Git-Tag, nachlaufendem Commit, höherem Manifest und Fallback', () => {
    const nonGitRepo = createTempRepo({ workspaceCargo: '0.2.0', desktopPkg: '0.2.0' });
    expect(resolveDesktopAppVersion({ repoRoot: nonGitRepo, envVersion: null })).toBe('0.2.0');

    const repo = createTempRepo({ workspaceCargo: '0.1.0', desktopPkg: '0.1.0' });
    const git = (...args) =>
      spawnSync('git', args, {
        cwd: repo,
        encoding: 'utf8',
        env: {
          ...process.env,
          GIT_AUTHOR_NAME: 'Test',
          GIT_AUTHOR_EMAIL: 'test@example.com',
          GIT_COMMITTER_NAME: 'Test',
          GIT_COMMITTER_EMAIL: 'test@example.com',
        },
      });
    expect(git('init', '-b', 'main').status).toBe(0);
    expect(git('add', '.').status).toBe(0);
    expect(git('commit', '-m', 'init').status).toBe(0);
    expect(git('tag', 'v0.3.0').status).toBe(0);

    expect(resolveDesktopAppVersion({ repoRoot: repo, envVersion: null })).toBe('0.3.0');

    fs.writeFileSync(path.join(repo, 'README.md'), 'change\n', 'utf8');
    expect(git('add', 'README.md').status).toBe(0);
    expect(git('commit', '-m', 'next').status).toBe(0);
    expect(resolveDesktopAppVersion({ repoRoot: repo, envVersion: null })).toBe('0.3.0-dev');

    const bumped = spawnSync(
      process.execPath,
      [scriptPath, '--repo-root', repo, '--set-version', '0.4.0'],
      { cwd: desktopRoot, encoding: 'utf8' },
    );
    expect(bumped.status).toBe(0);
    expect(resolveDesktopAppVersion({ repoRoot: repo, envVersion: null })).toBe('0.4.0');
    expect(resolveDesktopAppVersion({ repoRoot: repo, envVersion: 'v9.9.9' })).toBe('9.9.9');
  });

  it('läuft erfolgreich auf den echten Workspace-Manifesten', () => {
    const run = spawnSync(process.execPath, [scriptPath], {
      cwd: desktopRoot,
      encoding: 'utf8',
    });
    expect(run.status).toBe(0);
    expect(run.stdout).toContain('Release-Versionen OK:');
  });
});
