import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { afterEach, describe, expect, it } from 'vitest';

import {
  DEFAULT_REPO_ROOT,
  checkReleaseVersionFiles,
  evaluateReleaseVersions,
  formatVersionReport,
  parseCargoPackageVersion,
  parseCliOptions,
  parseSemver,
  parseTagVersion,
} from './check-release-version.mjs';

const testDir = path.dirname(fileURLToPath(import.meta.url));
const scriptPath = path.resolve(testDir, 'check-release-version.mjs');
const desktopRoot = path.resolve(testDir, '..');

const tempDirs = [];

function createTempRepo(versions = {}) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'release-version-test-'));
  tempDirs.push(root);

  const tauriConf = versions.tauriConf ?? '0.1.0';
  const tauriCargo = versions.tauriCargo ?? '0.1.0';
  const coreCargo = versions.coreCargo ?? '0.1.0';
  const desktopPkg = versions.desktopPkg ?? '0.1.0';

  const write = (relPath, content) => {
    const target = path.join(root, relPath);
    fs.mkdirSync(path.dirname(target), { recursive: true });
    fs.writeFileSync(target, content, 'utf8');
  };

  write('apps/desktop/src-tauri/tauri.conf.json', JSON.stringify({ version: tauriConf }, null, 2));
  write(
    'apps/desktop/src-tauri/Cargo.toml',
    `[package]\nname = "aibui-desktop"\nversion = "${tauriCargo}"\n`,
  );
  write(
    'crates/aibui-core/Cargo.toml',
    `[package]\nname = "aibui-core"\nversion = "${coreCargo}"\n`,
  );
  write('apps/desktop/package.json', JSON.stringify({ version: desktopPkg }, null, 2));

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
      githubOutputPath: null,
    });

    expect(
      parseCliOptions([
        '--repo-root',
        'tmp/repo',
        '--tag=v1.2.3-rc.1',
        '--github-output',
        'tmp/out.txt',
      ]),
    ).toEqual({
      repoRoot: path.resolve('tmp/repo'),
      tag: 'v1.2.3-rc.1',
      githubOutputPath: path.resolve('tmp/out.txt'),
    });

    expect(() => parseCliOptions(['--tag'])).toThrow('Fehlender Wert für Option --tag');
    expect(() => parseCliOptions(['--repo-root='])).toThrow('Fehlender Wert für Option --repo-root');
    expect(() => parseCliOptions(['--github-output'])).toThrow(
      'Fehlender Wert für Option --github-output',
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

  it('liest [package].version in Cargo.toml und ignoriert andere Sektionen', () => {
    const content = [
      '# Kommentar',
      '[dependencies]',
      'version = "9.9.9"',
      '',
      '[package]',
      'name = "demo"',
      'version = "0.2.0" # inline',
      '',
      '[dev-dependencies]',
      'version = "8.8.8"',
    ].join('\n');

    expect(parseCargoPackageVersion(content, 'Cargo.toml')).toBe('0.2.0');
    expect(() => parseCargoPackageVersion('[workspace]\nversion = "1.0.0"\n', 'Cargo.toml')).toThrow(
      'enthält kein Feld "version" im Abschnitt [package]',
    );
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

  it('akzeptiert synchrone Manifeste und erkennt Manifest- sowie Tag-Abweichungen', () => {
    const repo = createTempRepo();
    const ok = checkReleaseVersionFiles({ repoRoot: repo, tag: 'v0.1.0' });
    expect(ok.ok).toBe(true);
    expect(ok.version).toBe('0.1.0');
    expect(ok.isPrerelease).toBe(false);
    expect(formatVersionReport(ok)).toContain('Release-Versionen OK: 0.1.0 (Stable)');

    const mismatchRepo = createTempRepo({ coreCargo: '0.2.0' });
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

  it('schreibt version und is_prerelease korrekt in --github-output', () => {
    const repo = createTempRepo({
      tauriConf: '0.1.0-rc.1',
      tauriCargo: '0.1.0-rc.1',
      coreCargo: '0.1.0-rc.1',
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

  it('läuft erfolgreich auf den echten Workspace-Manifesten', () => {
    const run = spawnSync(process.execPath, [scriptPath], {
      cwd: desktopRoot,
      encoding: 'utf8',
    });
    expect(run.status).toBe(0);
    expect(run.stdout).toContain('Release-Versionen OK:');
  });
});
