import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const desktopRoot = path.resolve(scriptDir, '..');
export const DEFAULT_REPO_ROOT = path.resolve(desktopRoot, '..', '..');

const ALLOWED_OPTIONS =
  '--repo-root <pfad>, --tag <tag>, --sync-tag, --set-version <version>, --github-output <pfad>, --github-step-summary <pfad>';
const SEMVER_PATTERN =
  /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?(?:\+([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?$/;
const TOML_VERSION_PATTERN = /^\s*version\s*=\s*"([^"]+)"\s*(?:#.*)?$/;
const TOML_NAME_PATTERN = /^\s*name\s*=\s*"([^"]+)"\s*(?:#.*)?$/;
const TOML_SOURCE_PATTERN = /^\s*source\s*=/;
const TOML_VERSION_REPLACE_PATTERN = /^(\s*version\s*=\s*)"([^"]+)"(\s*(?:#.*)?)$/;
const JSON_VERSION_LINE_PATTERN = /^(\s*"version"\s*:\s*)"(?:\\.|[^"\\])*"(\s*,?\s*)$/;
const JSON_PACKAGES_KEY_PATTERN = /^\s*"packages"\s*:\s*\{/;
const JSON_ROOT_PKG_KEY_PATTERN = /^\s*""\s*:\s*\{/;
const LINE_SPLIT_PATTERN = /(\r?\n)/;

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
  let syncTag = false;
  let setVersion = null;
  let githubOutputPath = null;
  let githubStepSummaryPath = null;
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
    } else if (arg === '--sync-tag') {
      syncTag = true;
    } else if (arg === '--set-version') {
      setVersion = readOptionValue(argv, i, '--set-version');
      i += 1;
    } else if (arg.startsWith('--set-version=')) {
      setVersion = readEqualsOptionValue(arg, '--set-version');
    } else if (arg === '--github-output') {
      githubOutputPath = path.resolve(readOptionValue(argv, i, '--github-output'));
      i += 1;
    } else if (arg.startsWith('--github-output=')) {
      githubOutputPath = path.resolve(readEqualsOptionValue(arg, '--github-output'));
    } else if (arg === '--github-step-summary') {
      githubStepSummaryPath = path.resolve(readOptionValue(argv, i, '--github-step-summary'));
      i += 1;
    } else if (arg.startsWith('--github-step-summary=')) {
      githubStepSummaryPath = path.resolve(readEqualsOptionValue(arg, '--github-step-summary'));
    } else {
      unknown.push(arg);
    }
  }

  if (unknown.length > 0) {
    throw new Error(`Unbekannte Option(en): ${unknown.join(', ')} (erlaubt: ${ALLOWED_OPTIONS})`);
  }
  if (syncTag && setVersion !== null) {
    throw new Error('--sync-tag und --set-version können nicht gleichzeitig verwendet werden.');
  }
  if (syncTag && tag === null) {
    throw new Error('--sync-tag erfordert die Option --tag <tag>.');
  }

  return { repoRoot, tag, syncTag, setVersion, githubOutputPath, githubStepSummaryPath };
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

export function normalizeSetVersionInput(input) {
  if (typeof input !== 'string' || input.trim().length === 0) {
    return { ok: false, error: 'Version fehlt oder ist leer.' };
  }
  const trimmed = input.trim();
  const candidate = trimmed.startsWith('v') ? trimmed.slice(1) : trimmed;
  const parsed = parseSemver(candidate);
  if (!parsed) {
    return {
      ok: false,
      error: `Ungültige Version "${input}": erwartet wird eine gültige SemVer-Version (z. B. 0.2.0, v0.2.0 oder 0.2.0-rc.1).`,
    };
  }
  return { ok: true, semver: parsed };
}

function splitLinesWithEol(content) {
  const parts = content.split(LINE_SPLIT_PATTERN);
  const lines = [];
  for (let i = 0; i < parts.length; i += 2) {
    const text = parts[i];
    const eol = parts[i + 1] ?? '';
    if (i === parts.length - 1 && text === '' && eol === '') {
      continue;
    }
    lines.push({ text, eol });
  }
  return lines;
}

function joinLinesWithEol(lines) {
  return lines.map((line) => `${line.text}${line.eol}`).join('');
}

function parseCargoPackageField(content, pattern, fieldName, label = 'Cargo.toml') {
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
    const match = pattern.exec(rawLine);
    if (match) {
      return match[1];
    }
  }

  throw new Error(`${label} enthält kein Feld "${fieldName}" im Abschnitt [package].`);
}

export function parseCargoPackageVersion(content, label = 'Cargo.toml') {
  return parseCargoPackageField(content, TOML_VERSION_PATTERN, 'version', label);
}

export function parseCargoPackageName(content, label = 'Cargo.toml') {
  return parseCargoPackageField(content, TOML_NAME_PATTERN, 'name', label);
}

function parseJsonObject(content, label) {
  let data;
  try {
    data = JSON.parse(content);
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err);
    throw new Error(`${label} konnte nicht als JSON geparst werden: ${message}`, { cause: err });
  }
  if (!data || typeof data !== 'object' || Array.isArray(data)) {
    throw new Error(`${label} muss ein JSON-Objekt enthalten.`);
  }
  return data;
}

function parseJsonVersion(content, label) {
  const data = parseJsonObject(content, label);
  if (typeof data.version !== 'string') {
    throw new Error(`${label} enthält kein gültiges Zeichenketten-Feld "version".`);
  }
  return data.version;
}

function scanJsonLineState(line, state) {
  let { depth, inString, escaped } = state;
  for (let i = 0; i < line.length; i += 1) {
    const ch = line[i];
    if (inString) {
      if (escaped) {
        escaped = false;
      } else if (ch === '\\') {
        escaped = true;
      } else if (ch === '"') {
        inString = false;
      }
    } else if (ch === '"') {
      inString = true;
    } else if (ch === '{') {
      depth += 1;
    } else if (ch === '}') {
      depth -= 1;
    }
  }
  return { depth, inString, escaped };
}

export function replaceJsonTopLevelVersion(content, newVersion, label = 'JSON') {
  parseJsonVersion(content, label);
  const lines = splitLinesWithEol(content);
  let state = { depth: 0, inString: false, escaped: false };
  let replaced = false;

  for (const line of lines) {
    const atTopLevel = state.depth === 1 && !state.inString;
    if (atTopLevel && !replaced && JSON_VERSION_LINE_PATTERN.test(line.text)) {
      line.text = line.text.replace(
        JSON_VERSION_LINE_PATTERN,
        `$1${JSON.stringify(newVersion)}$2`,
      );
      replaced = true;
    }
    state = scanJsonLineState(line.text, state);
  }

  let updated;
  if (replaced) {
    updated = joinLinesWithEol(lines);
  } else {
    const data = parseJsonObject(content, label);
    data.version = newVersion;
    updated = `${JSON.stringify(data, null, 2)}\n`;
  }

  const verified = parseJsonVersion(updated, label);
  if (verified !== newVersion) {
    throw new Error(`Version in ${label} konnte nicht auf "${newVersion}" aktualisiert werden.`);
  }
  return updated;
}

export function replaceCargoPackageVersion(content, newVersion, label = 'Cargo.toml') {
  parseCargoPackageVersion(content, label);
  const lines = splitLinesWithEol(content);
  let inPackage = false;
  let replaced = false;

  for (const line of lines) {
    const trimmed = line.text.trim();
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
    if (inPackage && !replaced && TOML_VERSION_REPLACE_PATTERN.test(line.text)) {
      line.text = line.text.replace(TOML_VERSION_REPLACE_PATTERN, `$1"${newVersion}"$3`);
      replaced = true;
    }
  }

  const updated = joinLinesWithEol(lines);
  const verified = parseCargoPackageVersion(updated, label);
  if (!replaced || verified !== newVersion) {
    throw new Error(
      `Version in ${label} ([package]) konnte nicht auf "${newVersion}" aktualisiert werden.`,
    );
  }
  return updated;
}

function verifyPackageLockVersion(content, newVersion, expectRootPackageVersion, label) {
  const data = parseJsonObject(content, label);
  if (data.version !== newVersion) {
    throw new Error(`Root-Version in ${label} konnte nicht auf "${newVersion}" aktualisiert werden.`);
  }
  if (expectRootPackageVersion) {
    const rootPkg = data.packages?.[''];
    if (!rootPkg || rootPkg.version !== newVersion) {
      throw new Error(
        `packages[""].version in ${label} konnte nicht auf "${newVersion}" aktualisiert werden.`,
      );
    }
  }
}

export function replacePackageLockVersion(
  content,
  newVersion,
  label = 'apps/desktop/package-lock.json',
) {
  const original = parseJsonObject(content, label);
  const hasRootVersion = typeof original.version === 'string';
  const hasRootPackageEntry =
    Boolean(original.packages) &&
    typeof original.packages === 'object' &&
    !Array.isArray(original.packages) &&
    Boolean(original.packages['']) &&
    typeof original.packages[''] === 'object';
  const hasRootPackageVersion =
    hasRootPackageEntry && typeof original.packages[''].version === 'string';

  const lines = splitLinesWithEol(content);
  let state = { depth: 0, inString: false, escaped: false };
  let inPackages = false;
  let inRootPackage = false;
  let replacedTop = false;
  let replacedRootPkg = false;

  for (const line of lines) {
    const beforeDepth = state.depth;
    const beforeInString = state.inString;

    if (!beforeInString && beforeDepth === 1 && !inPackages) {
      if (!replacedTop && JSON_VERSION_LINE_PATTERN.test(line.text)) {
        line.text = line.text.replace(
          JSON_VERSION_LINE_PATTERN,
          `$1${JSON.stringify(newVersion)}$2`,
        );
        replacedTop = true;
      } else if (JSON_PACKAGES_KEY_PATTERN.test(line.text)) {
        inPackages = true;
      }
    } else if (!beforeInString && inPackages && beforeDepth === 2 && !inRootPackage) {
      if (JSON_ROOT_PKG_KEY_PATTERN.test(line.text)) {
        inRootPackage = true;
      }
    } else if (!beforeInString && inRootPackage && beforeDepth === 3) {
      if (!replacedRootPkg && JSON_VERSION_LINE_PATTERN.test(line.text)) {
        line.text = line.text.replace(
          JSON_VERSION_LINE_PATTERN,
          `$1${JSON.stringify(newVersion)}$2`,
        );
        replacedRootPkg = true;
      }
    }

    state = scanJsonLineState(line.text, state);
    if (inRootPackage && state.depth < 3) {
      inRootPackage = false;
    }
    if (inPackages && state.depth < 2) {
      inPackages = false;
    }
  }

  const lineUpdateComplete =
    (!hasRootVersion || replacedTop) && (!hasRootPackageVersion || replacedRootPkg);

  let updated;
  if (lineUpdateComplete) {
    updated = joinLinesWithEol(lines);
  } else {
    original.version = newVersion;
    if (hasRootPackageEntry) {
      original.packages[''].version = newVersion;
    }
    updated = `${JSON.stringify(original, null, 2)}\n`;
  }

  verifyPackageLockVersion(updated, newVersion, hasRootPackageEntry, label);
  return updated;
}

function updateCargoLockBlock(blockLines, packageNames, newVersion) {
  let pkgName = null;
  let hasSource = false;
  let versionLineIndex = -1;
  let previousVersion = null;

  for (let i = 0; i < blockLines.length; i += 1) {
    const trimmed = blockLines[i].text.trim();
    if (trimmed.length === 0 || trimmed.startsWith('#')) {
      continue;
    }
    const nameMatch = TOML_NAME_PATTERN.exec(blockLines[i].text);
    if (nameMatch && pkgName === null) {
      pkgName = nameMatch[1];
      continue;
    }
    if (TOML_SOURCE_PATTERN.test(blockLines[i].text)) {
      hasSource = true;
      continue;
    }
    const verMatch = TOML_VERSION_REPLACE_PATTERN.exec(blockLines[i].text);
    if (verMatch && versionLineIndex === -1) {
      versionLineIndex = i;
      previousVersion = verMatch[2];
    }
  }

  if (!pkgName || !packageNames.has(pkgName) || hasSource || versionLineIndex === -1) {
    return null;
  }
  if (previousVersion === newVersion) {
    return null;
  }

  blockLines[versionLineIndex].text = blockLines[versionLineIndex].text.replace(
    TOML_VERSION_REPLACE_PATTERN,
    `$1"${newVersion}"$3`,
  );
  return { name: pkgName, from: previousVersion, to: newVersion };
}

export function replaceCargoLockWorkspaceVersions(content, packageNames, newVersion) {
  const names = packageNames instanceof Set ? packageNames : new Set(packageNames);
  const lines = splitLinesWithEol(content);
  const updatedPackages = [];
  let inPackage = false;
  let blockLines = [];

  const flushBlock = () => {
    if (inPackage && blockLines.length > 0) {
      const change = updateCargoLockBlock(blockLines, names, newVersion);
      if (change) {
        updatedPackages.push(change);
      }
    }
    blockLines = [];
  };

  for (const line of lines) {
    const trimmed = line.text.trim();
    if (trimmed === '[[package]]') {
      flushBlock();
      inPackage = true;
      continue;
    }
    if (trimmed.startsWith('[')) {
      flushBlock();
      inPackage = false;
      continue;
    }
    if (inPackage) {
      blockLines.push(line);
    }
  }
  flushBlock();

  return {
    content: joinLinesWithEol(lines),
    updatedPackages,
  };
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
      violations.push(`Ungültige SemVer-Version "${entry.version}" in ${entry.relPath}.`);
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
    throw new Error(`Manifest konnte nicht gelesen werden (${relPath}): ${message}`, { cause: err });
  }
}

function readManifestEntries(repoRoot) {
  return MANIFEST_DEFS.map((def) => {
    const fullPath = path.join(repoRoot, def.relPath);
    const content = readManifestFile(fullPath, def.relPath);
    const version =
      def.kind === 'cargo'
        ? parseCargoPackageVersion(content, def.relPath)
        : parseJsonVersion(content, def.relPath);
    return { key: def.key, relPath: def.relPath, version: version.trim() };
  });
}

function readManifestEntriesSafe(repoRoot) {
  const entries = [];
  for (const def of MANIFEST_DEFS) {
    try {
      const fullPath = path.join(repoRoot, def.relPath);
      const content = fs.readFileSync(fullPath, 'utf8');
      const version =
        def.kind === 'cargo'
          ? parseCargoPackageVersion(content, def.relPath)
          : parseJsonVersion(content, def.relPath);
      entries.push({ key: def.key, relPath: def.relPath, version: version.trim() });
    } catch {
      // Best-effort für Fehlerberichte; fehlende/defekte Dateien werden nicht verändert.
    }
  }
  return entries;
}

export function checkReleaseVersionFiles({ repoRoot = DEFAULT_REPO_ROOT, tag = null } = {}) {
  const entries = readManifestEntries(repoRoot);
  return evaluateReleaseVersions(entries, tag);
}

export function syncReleaseVersionFiles({ repoRoot = DEFAULT_REPO_ROOT, targetVersion } = {}) {
  const parsed = parseSemver(targetVersion);
  if (!parsed) {
    throw new Error(
      `Ungültige Zielversion "${targetVersion}": erwartet wird eine gültige SemVer-Version.`,
    );
  }
  const normalizedVersion = parsed.raw;
  const previousVersions = [];
  const changes = [];
  const cargoPackageNames = new Set();

  for (const def of MANIFEST_DEFS) {
    const fullPath = path.join(repoRoot, def.relPath);
    const content = readManifestFile(fullPath, def.relPath);
    const prevVersion =
      def.kind === 'cargo'
        ? parseCargoPackageVersion(content, def.relPath).trim()
        : parseJsonVersion(content, def.relPath).trim();
    previousVersions.push({ key: def.key, relPath: def.relPath, version: prevVersion });

    if (def.kind === 'cargo') {
      cargoPackageNames.add(parseCargoPackageName(content, def.relPath));
    }

    const updated =
      def.kind === 'cargo'
        ? replaceCargoPackageVersion(content, normalizedVersion, def.relPath)
        : replaceJsonTopLevelVersion(content, normalizedVersion, def.relPath);

    if (updated !== content) {
      fs.writeFileSync(fullPath, updated, 'utf8');
      changes.push({ relPath: def.relPath, from: prevVersion, to: normalizedVersion });
    }
  }

  const packageLockRelPath = 'apps/desktop/package-lock.json';
  const packageLockPath = path.join(repoRoot, packageLockRelPath);
  if (fs.existsSync(packageLockPath)) {
    const content = readManifestFile(packageLockPath, packageLockRelPath);
    const prevData = parseJsonObject(content, packageLockRelPath);
    const prevVersion = typeof prevData.version === 'string' ? prevData.version : 'unbekannt';
    const updated = replacePackageLockVersion(content, normalizedVersion, packageLockRelPath);
    if (updated !== content) {
      fs.writeFileSync(packageLockPath, updated, 'utf8');
      changes.push({ relPath: packageLockRelPath, from: prevVersion, to: normalizedVersion });
    }
  }

  const cargoLockRelPath = 'Cargo.lock';
  const cargoLockPath = path.join(repoRoot, cargoLockRelPath);
  if (fs.existsSync(cargoLockPath) && cargoPackageNames.size > 0) {
    const content = readManifestFile(cargoLockPath, cargoLockRelPath);
    const { content: updated, updatedPackages } = replaceCargoLockWorkspaceVersions(
      content,
      cargoPackageNames,
      normalizedVersion,
    );
    if (updated !== content) {
      fs.writeFileSync(cargoLockPath, updated, 'utf8');
      const prevUnique = [...new Set(updatedPackages.map((p) => p.from))];
      changes.push({
        relPath: cargoLockRelPath,
        from: prevUnique.join(', ') || 'unbekannt',
        to: normalizedVersion,
      });
    }
  }

  return {
    targetVersion: normalizedVersion,
    previousVersions,
    changes,
    updatedCount: changes.length,
  };
}

export function resolveReleaseVersions({
  repoRoot = DEFAULT_REPO_ROOT,
  tag = null,
  syncTag = false,
  setVersion = null,
} = {}) {
  if (setVersion !== null) {
    const normalized = normalizeSetVersionInput(setVersion);
    if (!normalized.ok) {
      return {
        ok: false,
        version: null,
        isPrerelease: false,
        tag,
        entries: readManifestEntriesSafe(repoRoot),
        violations: [normalized.error],
        failureKind: 'invalid_version',
        syncInfo: null,
      };
    }

    const sync = syncReleaseVersionFiles({ repoRoot, targetVersion: normalized.semver.raw });
    const checked = checkReleaseVersionFiles({ repoRoot, tag });
    return {
      ...checked,
      failureKind: checked.ok ? null : 'mismatch',
      syncInfo: {
        mode: 'set',
        synced: sync.updatedCount > 0,
        previousVersions: sync.previousVersions,
        changes: sync.changes,
      },
    };
  }

  if (syncTag) {
    const parsedTag = parseTagVersion(tag);
    if (!parsedTag.ok) {
      return {
        ok: false,
        version: null,
        isPrerelease: false,
        tag: null,
        entries: readManifestEntriesSafe(repoRoot),
        violations: [parsedTag.error],
        failureKind: 'invalid_tag',
        syncInfo: null,
      };
    }

    const sync = syncReleaseVersionFiles({ repoRoot, targetVersion: parsedTag.semver.raw });
    const checked = checkReleaseVersionFiles({ repoRoot, tag: parsedTag.tag });
    return {
      ...checked,
      failureKind: checked.ok ? null : 'mismatch',
      syncInfo: {
        mode: 'tag',
        synced: sync.updatedCount > 0,
        previousVersions: sync.previousVersions,
        changes: sync.changes,
      },
    };
  }

  const checked = checkReleaseVersionFiles({ repoRoot, tag });
  let failureKind = null;
  if (!checked.ok) {
    failureKind = tag !== null && !parseTagVersion(tag).ok ? 'invalid_tag' : 'mismatch';
  }
  return { ...checked, failureKind, syncInfo: null };
}

function formatPreviousVersionSummary(previousVersions = []) {
  const unique = [...new Set(previousVersions.map((entry) => entry.version).filter(Boolean))];
  return unique.length > 0 ? unique.join(', ') : 'unbekannt';
}

function resolveSuggestedVersion(result) {
  if (result.tag) {
    const parsedTag = parseTagVersion(result.tag);
    if (parsedTag.ok) {
      return parsedTag.semver.raw;
    }
  }
  return result.version ?? '0.2.0';
}

function buildFailureHints(result) {
  if (result.failureKind === 'invalid_tag') {
    return [
      'Gültige Release-Tags beginnen mit "v" und enthalten eine SemVer-Version (z. B. v0.2.0 oder v0.2.0-rc.1).',
      'Es wurden keine Manifest-Dateien verändert. Lege das Tag mit gültiger SemVer-Version neu an.',
    ];
  }
  if (result.failureKind === 'invalid_version') {
    return [
      'Gib eine gültige SemVer-Version an (z. B. 0.2.0, v0.2.0 oder 0.2.0-rc.1).',
      'Es wurden keine Manifest-Dateien verändert.',
    ];
  }
  const suggested = resolveSuggestedVersion(result);
  return [
    `Lokales Angleichen aller Manifeste & Lockfiles: cd apps/desktop && npm run version:set -- ${suggested}`,
    'Bei einem v*-Tag-Push im Release-Workflow übernimmt die CI die Tag-Version automatisch (--sync-tag).',
  ];
}

export function formatVersionReport(result) {
  if (!result.ok) {
    return [
      'Release-Versionsprüfung fehlgeschlagen:',
      ...result.violations.map((v) => `- ${v}`),
      '',
      'Hinweis:',
      ...buildFailureHints(result).map((h) => `- ${h}`),
    ].join('\n');
  }

  const channel = result.isPrerelease ? 'Pre-Release' : 'Stable';
  if (result.syncInfo?.synced) {
    const prevSummary = formatPreviousVersionSummary(result.syncInfo.previousVersions);
    const headline =
      result.syncInfo.mode === 'tag'
        ? `Release-Versionen aus Git-Tag ${result.tag} übernommen: ${result.version} (${channel}, vorher in Manifesten: ${prevSummary})`
        : `Release-Versionen gesetzt: ${result.version} (${channel}, vorher in Manifesten: ${prevSummary})`;
    return [
      headline,
      ...result.syncInfo.changes.map((change) => `- ${change.relPath}: ${change.from} → ${change.to}`),
    ].join('\n');
  }

  const lines = [
    `Release-Versionen OK: ${result.version} (${channel})`,
    ...result.entries.map((entry) => `- ${entry.relPath}: ${entry.version}`),
  ];
  if (result.tag) {
    lines.push(`- Git-Tag: ${result.tag}`);
  }
  return lines.join('\n');
}

function formatSyncStatusLine(result) {
  const prevSummary = formatPreviousVersionSummary(result.syncInfo?.previousVersions);
  if (result.syncInfo?.mode === 'tag') {
    return result.syncInfo.synced
      ? `Aus Git-Tag \`${result.tag}\` übernommen (vorher in Manifesten: \`${prevSummary}\`).`
      : `Manifeste waren bereits synchron mit \`${result.tag}\`.`;
  }
  if (result.syncInfo?.mode === 'set') {
    return result.syncInfo.synced
      ? `Manifeste auf \`${result.version}\` aktualisiert (vorher: \`${prevSummary}\`).`
      : `Manifeste waren bereits synchron auf \`${result.version}\`.`;
  }
  return 'Alle Manifeste sind synchron.';
}

export function formatGithubStepSummary(result) {
  if (result.ok) {
    const channel = result.isPrerelease ? 'Pre-Release' : 'Stable';
    const lines = [
      '## Release-Version',
      '',
      `- **Build-Version:** \`${result.version}\``,
      `- **Kanal:** ${channel}`,
    ];
    if (result.tag) {
      lines.push(`- **Git-Tag:** \`${result.tag}\``);
    }
    lines.push(`- **Status:** ${formatSyncStatusLine(result)}`);
    if (result.syncInfo?.changes?.length > 0) {
      lines.push('', '| Datei | Vorher | Neu |', '| --- | --- | --- |');
      for (const change of result.syncInfo.changes) {
        lines.push(`| \`${change.relPath}\` | \`${change.from}\` | \`${change.to}\` |`);
      }
    }
    return lines.join('\n');
  }

  const lines = [
    '## Release-Versionsprüfung fehlgeschlagen',
    '',
    ...result.violations.map((v) => `- ${v}`),
  ];
  if (result.entries?.length > 0) {
    lines.push('', '| Datei | Aktuelle Version |', '| --- | --- |');
    for (const entry of result.entries) {
      lines.push(`| \`${entry.relPath}\` | \`${entry.version}\` |`);
    }
  }
  lines.push('', '### Lösung', '');
  if (result.failureKind === 'invalid_tag') {
    lines.push(
      'Lege das Release-Tag mit gültiger SemVer-Version neu an (z. B. `v0.2.0` oder `v0.2.0-rc.1`). Es wurden keine Manifest-Dateien verändert.',
    );
  } else if (result.failureKind === 'invalid_version') {
    lines.push(
      'Gib eine gültige SemVer-Version an (z. B. `0.2.0`, `v0.2.0` oder `0.2.0-rc.1`). Es wurden keine Manifest-Dateien verändert.',
    );
  } else {
    const suggested = resolveSuggestedVersion(result);
    lines.push(
      'Synchronisiere alle vier Manifeste (+ Lockfiles) lokal mit:',
      '',
      '```bash',
      'cd apps/desktop',
      `npm run version:set -- ${suggested}`,
      '```',
      '',
      'Für ein normales GitHub-Release genügt ein `v*`-Tag mit gültiger SemVer-Version – die Release-Pipeline übernimmt diese Version beim Build automatisch.',
    );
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

export function writeGithubStepSummary(summaryPath, result) {
  if (!summaryPath) {
    return;
  }
  fs.appendFileSync(summaryPath, `${formatGithubStepSummary(result)}\n`, 'utf8');
}

function escapeWorkflowAnnotation(message) {
  return message.replaceAll('%', '%25').replaceAll('\r', '%0D').replaceAll('\n', '%0A');
}

export function main(argv = process.argv.slice(2)) {
  const options = parseCliOptions(argv);
  const result = resolveReleaseVersions(options);
  writeGithubStepSummary(options.githubStepSummaryPath, result);
  if (result.ok) {
    writeGithubOutput(options.githubOutputPath, result);
    console.log(formatVersionReport(result));
  } else {
    if (process.env.GITHUB_ACTIONS === 'true') {
      console.error(
        `::error title=Release-Versionsprüfung fehlgeschlagen::${escapeWorkflowAnnotation(result.violations.join(' | '))}`,
      );
    }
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
