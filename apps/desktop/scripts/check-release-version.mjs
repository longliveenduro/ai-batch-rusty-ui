import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const desktopRoot = path.resolve(scriptDir, '..');
export const DEFAULT_REPO_ROOT = path.resolve(desktopRoot, '..', '..');

const ALLOWED_OPTIONS = '--repo-root <pfad>, --tag <tag>, --github-output <pfad>';
const SEMVER_PATTERN =
  /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?(?:\+([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?$/;
const TOML_VERSION_PATTERN = /^\s*version\s*=\s*"([^"]+)"\s*(?:#.*)?$/;

export const MANIFEST_DEFS = [
  { key: 'tauri.conf.json', relPath: 'apps/desktop/src-tauri/tauri.conf.json', kind: 'json' },
  { key: 'apps/desktop/src-tauri/Cargo.toml', relPath: 'apps/desktop/src-tauri/Cargo.toml', kind: 'cargo' },
  { key: 'crates/aibui-core/Cargo.toml', relPath: 'crates/aibui-core/Cargo.toml', kind: 'cargo' },
  { key: 'apps/desktop/package.json', relPath: 'apps/desktop/package.json', kind: 'json' },
];

function readOptionValue(argv, index, optionName) {
  const value = argv[index + 1];
  if (value === undefined || value.length === 0 || value.startsWith('--')) {
    throw new Error(`Fehlender Wert für Option ${optionName} (erlaubt: ${ALLOWED_OPTIONS})`);
  }
  return value;
}

function readEqualsOptionValue(arg, optionName) {
  const value = arg.slice(optionName.length + 1);
  if (value.length === 0) {
    throw new Error(`Fehlender Wert für Option ${optionName} (erlaubt: ${ALLOWED_OPTIONS})`);
  }
  return value;
}

export function parseCliOptions(argv) {
  let repoRoot = DEFAULT_REPO_ROOT;
  let tag = null;
  let githubOutputPath = null;
  const unknown = [];

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--repo-root') {
      repoRoot = path.resolve(readOptionValue(argv, i, '--repo-root'));
      i += 1;
    } else if (arg.startsWith('--repo-root=')) {
      repoRoot = path.resolve(readEqualsOptionValue(arg, '--repo-root'));
    } else if (arg === '--tag') {
      tag = readOptionValue(argv, i, '--tag');
      i += 1;
    } else if (arg.startsWith('--tag=')) {
      tag = readEqualsOptionValue(arg, '--tag');
    } else if (arg === '--github-output') {
      githubOutputPath = path.resolve(readOptionValue(argv, i, '--github-output'));
      i += 1;
    } else if (arg.startsWith('--github-output=')) {
      githubOutputPath = path.resolve(readEqualsOptionValue(arg, '--github-output'));
    } else {
      unknown.push(arg);
    }
  }

  if (unknown.length > 0) {
    throw new Error(`Unbekannte Option(en): ${unknown.join(', ')} (erlaubt: ${ALLOWED_OPTIONS})`);
  }

  return { repoRoot, tag, githubOutputPath };
}

export function parseSemver(version) {
  if (typeof version !== 'string') return null;
  const raw = version.trim();
  const match = SEMVER_PATTERN.exec(raw);
  if (!match) return null;
  return {
    major: Number(match[1]),
    minor: Number(match[2]),
    patch: Number(match[3]),
    prerelease: match[4] ?? null,
    build: match[5] ?? null,
    raw,
  };
}

export function parseCargoPackageVersion(content, label = 'Cargo.toml') {
  const lines = content.split(/\r?\n/);
  let inPackage = false;

  for (const rawLine of lines) {
    const trimmed = rawLine.trim();
    if (trimmed.length === 0 || trimmed.startsWith('#')) {
      continue;
    }
    if (trimmed === '[package]') {
      inPackage = true;
      continue;
    }
    if (trimmed.startsWith('[')) {
      inPackage = false;
      continue;
    }
    if (!inPackage) {
      continue;
    }
    const match = TOML_VERSION_PATTERN.exec(rawLine);
    if (match) {
      return match[1];
    }
  }

  throw new Error(`${label} enthält kein Feld "version" im Abschnitt [package].`);
}

function parseJsonVersion(content, label) {
  let data;
  try {
    data = JSON.parse(content);
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err);
    throw new Error(`${label} konnte nicht als JSON geparst werden: ${message}`);
  }
  if (!data || typeof data !== 'object' || typeof data.version !== 'string') {
    throw new Error(`${label} enthält kein gültiges Zeichenketten-Feld "version".`);
  }
  return data.version;
}

export function parseTagVersion(tag) {
  if (typeof tag !== 'string') {
    return { ok: false, error: 'Tag fehlt oder ist keine Zeichenkette.' };
  }
  const normalized = tag.trim().replace(/^refs\/tags\//, '');
  if (!normalized.startsWith('v')) {
    return {
      ok: false,
      error: `Ungültiges Release-Tag "${tag}": erwartet wird ein führendes "v" (z. B. v0.1.0 oder v0.1.0-rc.1).`,
    };
  }
  const parsed = parseSemver(normalized.slice(1));
  if (!parsed) {
    return {
      ok: false,
      error: `Ungültiges Release-Tag "${tag}": "${normalized.slice(1)}" ist keine gültige SemVer-Version.`,
    };
  }
  return { ok: true, tag: normalized, semver: parsed };
}

export function evaluateReleaseVersions(entries, tag = null) {
  const violations = [];
  const validVersions = new Map();

  for (const entry of entries) {
    const parsed = parseSemver(entry.version);
    if (!parsed) {
      violations.push(
        `Ungültige SemVer-Version "${entry.version}" in ${entry.relPath}.`,
      );
      continue;
    }
    const list = validVersions.get(parsed.raw) ?? [];
    list.push(entry.relPath);
    validVersions.set(parsed.raw, list);
  }

  if (validVersions.size > 1) {
    const details = entries.map((e) => `${e.relPath}=${e.version}`).join(', ');
    violations.push(
      `Versionsabweichung zwischen Manifesten (${details}) – alle vier Dateien müssen exakt dieselbe Version tragen.`,
    );
  }

  const resolvedVersion = validVersions.size === 1 ? [...validVersions.keys()][0] : null;
  const resolvedSemver = resolvedVersion ? parseSemver(resolvedVersion) : null;
  let tagInfo = null;

  if (tag !== null) {
    const parsedTag = parseTagVersion(tag);
    if (!parsedTag.ok) {
      violations.push(parsedTag.error);
    } else {
      tagInfo = parsedTag.tag;
      if (resolvedVersion !== null && parsedTag.semver.raw !== resolvedVersion) {
        violations.push(
          `Tag-Abweichung: Git-Tag "${parsedTag.tag}" entspricht "${parsedTag.semver.raw}", aber die Manifeste stehen auf "${resolvedVersion}".`,
        );
      }
    }
  }

  return {
    ok: violations.length === 0,
    version: resolvedVersion,
    isPrerelease: resolvedSemver ? resolvedSemver.prerelease !== null : false,
    tag: tagInfo,
    entries,
    violations,
  };
}

function readManifestFile(filePath, relPath) {
  try {
    return fs.readFileSync(filePath, 'utf8');
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err);
    throw new Error(`Manifest konnte nicht gelesen werden (${relPath}): ${message}`);
  }
}

export function checkReleaseVersionFiles({ repoRoot = DEFAULT_REPO_ROOT, tag = null } = {}) {
  const entries = MANIFEST_DEFS.map((def) => {
    const fullPath = path.join(repoRoot, def.relPath);
    const content = readManifestFile(fullPath, def.relPath);
    const version =
      def.kind === 'cargo'
        ? parseCargoPackageVersion(content, def.relPath)
        : parseJsonVersion(content, def.relPath);
    return { key: def.key, relPath: def.relPath, version: version.trim() };
  });

  return evaluateReleaseVersions(entries, tag);
}

export function formatVersionReport(result) {
  if (!result.ok) {
    return [
      'Release-Versionsprüfung fehlgeschlagen:',
      ...result.violations.map((v) => `- ${v}`),
    ].join('\n');
  }

  const channel = result.isPrerelease ? 'Pre-Release' : 'Stable';
  const lines = [
    `Release-Versionen OK: ${result.version} (${channel})`,
    ...result.entries.map((entry) => `- ${entry.relPath}: ${entry.version}`),
  ];
  if (result.tag) {
    lines.push(`- Git-Tag: ${result.tag}`);
  }
  return lines.join('\n');
}

export function writeGithubOutput(outputPath, result) {
  if (!outputPath || !result.ok || !result.version) {
    return;
  }
  const payload = `version=${result.version}\nis_prerelease=${result.isPrerelease ? 'true' : 'false'}\n`;
  fs.appendFileSync(outputPath, payload, 'utf8');
}

export function main(argv = process.argv.slice(2)) {
  const options = parseCliOptions(argv);
  const result = checkReleaseVersionFiles(options);
  if (result.ok) {
    writeGithubOutput(options.githubOutputPath, result);
    console.log(formatVersionReport(result));
  } else {
    console.error(formatVersionReport(result));
    process.exitCode = 1;
  }
}

const isMainModule =
  Boolean(process.argv[1]) &&
  path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);

if (isMainModule) {
  try {
    main();
  } catch (err) {
    console.error(err instanceof Error ? err.message : err);
    process.exitCode = 1;
  }
}
