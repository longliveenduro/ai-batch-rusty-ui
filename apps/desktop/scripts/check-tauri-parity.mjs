import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const desktopRoot = path.resolve(scriptDir, '..');
const repoRoot = path.resolve(desktopRoot, '..', '..');

export const DEFAULT_CARGO_LOCK_PATH = path.join(repoRoot, 'Cargo.lock');
export const DEFAULT_PACKAGE_LOCK_PATH = path.join(desktopRoot, 'package-lock.json');

const ALLOWED_OPTIONS = '--cargo-lock <pfad>, --package-lock <pfad>';
const SEMVER_PATTERN =
  /^(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.-]+))?(?:\+([0-9A-Za-z.-]+))?$/;
const PACKAGE_LOCK_KEY_PATTERN = /(?:^|\/)node_modules\/(@[^/]+\/[^/]+|[^/]+)$/;
const NPM_PLUGIN_PATTERN = /^@tauri-apps\/plugin-([a-z0-9-]+)$/;
const TOML_STRING_FIELD_PATTERN = /^(name|version)\s*=\s*"([^"]+)"\s*$/;

function readOptionValue(argv, index, optionName) {
  const value = argv[index + 1];
  if (value === undefined || value.length === 0 || value.startsWith('--')) {
    throw new Error(`Fehlender Pfadwert für Option ${optionName} (erlaubt: ${ALLOWED_OPTIONS})`);
  }
  return value;
}

export function parseCliOptions(argv) {
  let cargoLockPath = DEFAULT_CARGO_LOCK_PATH;
  let packageLockPath = DEFAULT_PACKAGE_LOCK_PATH;
  const unknown = [];

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--cargo-lock') {
      cargoLockPath = path.resolve(readOptionValue(argv, i, '--cargo-lock'));
      i += 1;
    } else if (arg.startsWith('--cargo-lock=')) {
      const value = arg.slice('--cargo-lock='.length);
      if (value.length === 0) {
        throw new Error(`Fehlender Pfadwert für Option --cargo-lock (erlaubt: ${ALLOWED_OPTIONS})`);
      }
      cargoLockPath = path.resolve(value);
    } else if (arg === '--package-lock') {
      packageLockPath = path.resolve(readOptionValue(argv, i, '--package-lock'));
      i += 1;
    } else if (arg.startsWith('--package-lock=')) {
      const value = arg.slice('--package-lock='.length);
      if (value.length === 0) {
        throw new Error(
          `Fehlender Pfadwert für Option --package-lock (erlaubt: ${ALLOWED_OPTIONS})`,
        );
      }
      packageLockPath = path.resolve(value);
    } else {
      unknown.push(arg);
    }
  }

  if (unknown.length > 0) {
    throw new Error(`Unbekannte Option(en): ${unknown.join(', ')} (erlaubt: ${ALLOWED_OPTIONS})`);
  }

  return { cargoLockPath, packageLockPath };
}

export function parseSemver(version) {
  if (typeof version !== 'string') return null;
  const match = SEMVER_PATTERN.exec(version.trim());
  if (!match) return null;
  return {
    major: Number(match[1]),
    minor: Number(match[2]),
    patch: Number(match[3]),
    prerelease: match[4] ?? null,
    build: match[5] ?? null,
    raw: version.trim(),
  };
}

function addVersion(map, name, version) {
  const existing = map.get(name);
  if (existing) {
    if (!existing.includes(version)) {
      existing.push(version);
    }
  } else {
    map.set(name, [version]);
  }
}

function sortPackageVersions(map) {
  const sorted = new Map();
  const keys = [...map.keys()].sort((a, b) => a.localeCompare(b));
  for (const key of keys) {
    sorted.set(
      key,
      [...map.get(key)].sort((a, b) => a.localeCompare(b)),
    );
  }
  return sorted;
}

export function parseCargoLock(content) {
  const packages = new Map();
  const lines = content.split(/\r?\n/);
  let inPackage = false;
  let currentName = null;
  let currentVersion = null;
  let packageCount = 0;

  const flushCurrent = () => {
    if (inPackage && currentName && currentVersion) {
      addVersion(packages, currentName, currentVersion);
      packageCount += 1;
    }
    currentName = null;
    currentVersion = null;
  };

  for (const rawLine of lines) {
    const trimmed = rawLine.trim();
    if (trimmed.length === 0 || trimmed.startsWith('#')) {
      continue;
    }
    if (trimmed === '[[package]]') {
      flushCurrent();
      inPackage = true;
      continue;
    }
    if (trimmed.startsWith('[')) {
      flushCurrent();
      inPackage = false;
      continue;
    }
    if (!inPackage) {
      continue;
    }
    const fieldMatch = TOML_STRING_FIELD_PATTERN.exec(rawLine);
    if (!fieldMatch) {
      continue;
    }
    if (fieldMatch[1] === 'name') {
      currentName = fieldMatch[2];
    } else if (fieldMatch[1] === 'version') {
      currentVersion = fieldMatch[2];
    }
  }

  flushCurrent();

  if (packageCount === 0) {
    throw new Error('Cargo.lock enthält keine gültigen [[package]]-Einträge.');
  }

  return sortPackageVersions(packages);
}

function collectDeclaredPluginSlugs(rootPackage) {
  const slugs = new Set();
  if (!rootPackage || typeof rootPackage !== 'object') {
    return [];
  }
  for (const section of ['dependencies', 'devDependencies']) {
    const deps = rootPackage[section];
    if (!deps || typeof deps !== 'object' || Array.isArray(deps)) {
      continue;
    }
    for (const depName of Object.keys(deps)) {
      const match = NPM_PLUGIN_PATTERN.exec(depName);
      if (match) {
        slugs.add(match[1]);
      }
    }
  }
  return [...slugs].sort((a, b) => a.localeCompare(b));
}

export function parsePackageLock(content) {
  let lock;
  try {
    lock = JSON.parse(content);
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err);
    throw new Error(
      `apps/desktop/package-lock.json konnte nicht als JSON geparst werden: ${message}`,
      { cause: err },
    );
  }

  if (!lock || typeof lock !== 'object' || !lock.packages || typeof lock.packages !== 'object' || Array.isArray(lock.packages)) {
    throw new Error(
      'apps/desktop/package-lock.json besitzt kein gültiges Feld "packages" (erwartet wird lockfileVersion ≥ 2).',
    );
  }

  const packages = new Map();
  for (const [pkgPath, entry] of Object.entries(lock.packages)) {
    if (!entry || typeof entry !== 'object') {
      continue;
    }
    const keyMatch = PACKAGE_LOCK_KEY_PATTERN.exec(pkgPath);
    if (!keyMatch) {
      continue;
    }
    if (typeof entry.version === 'string' && entry.version.trim().length > 0) {
      addVersion(packages, keyMatch[1], entry.version.trim());
    }
  }

  return {
    packages: sortPackageVersions(packages),
    declaredPluginSlugs: collectDeclaredPluginSlugs(lock.packages['']),
  };
}

function resolveUniqueSemver(map, pkgName, lockLabel, violations) {
  const versions = map.get(pkgName) ?? [];
  if (versions.length === 0) {
    violations.push(`Paket "${pkgName}" fehlt in ${lockLabel}.`);
    return null;
  }
  if (versions.length > 1) {
    violations.push(
      `Paket "${pkgName}" liegt in ${lockLabel} in mehreren Versionen vor (${versions.join(', ')}) – eine eindeutige Version ist erforderlich.`,
    );
    return null;
  }
  const parsed = parseSemver(versions[0]);
  if (!parsed) {
    violations.push(`Ungültige SemVer-Version "${versions[0]}" für "${pkgName}" in ${lockLabel}.`);
    return null;
  }
  return parsed;
}

function checkCoreParity(cargoPackages, npmPackages, violations) {
  const rust = resolveUniqueSemver(cargoPackages, 'tauri', 'Cargo.lock', violations);
  const npm = resolveUniqueSemver(
    npmPackages,
    '@tauri-apps/api',
    'apps/desktop/package-lock.json',
    violations,
  );

  if (!rust || !npm) {
    return { rust: rust?.raw ?? null, npm: npm?.raw ?? null, ok: false };
  }

  const ok =
    rust.major === npm.major && rust.minor === npm.minor && rust.prerelease === npm.prerelease;
  if (!ok) {
    violations.push(
      `Core-Versionsabweichung: tauri ${rust.raw} (Cargo.lock) passt nicht zu @tauri-apps/api ${npm.raw} (apps/desktop/package-lock.json) – erwartet wird gleiche Major.Minor-Version.`,
    );
  }
  return { rust: rust.raw, npm: npm.raw, ok };
}

function collectPluginSlugs(npmPackages, extraPluginSlugs) {
  const slugs = new Set();
  for (const pkgName of npmPackages.keys()) {
    const match = NPM_PLUGIN_PATTERN.exec(pkgName);
    if (match) {
      slugs.add(match[1]);
    }
  }
  for (const slug of extraPluginSlugs) {
    if (typeof slug === 'string' && slug.length > 0) {
      slugs.add(slug);
    }
  }
  return [...slugs].sort((a, b) => a.localeCompare(b));
}

function checkPluginParity(slug, cargoPackages, npmPackages, violations) {
  const rustName = `tauri-plugin-${slug}`;
  const npmName = `@tauri-apps/plugin-${slug}`;
  const rust = resolveUniqueSemver(cargoPackages, rustName, 'Cargo.lock', violations);
  const npm = resolveUniqueSemver(
    npmPackages,
    npmName,
    'apps/desktop/package-lock.json',
    violations,
  );

  if (!rust || !npm) {
    return { slug, rustName, npmName, rust: rust?.raw ?? null, npm: npm?.raw ?? null, ok: false };
  }

  const ok =
    rust.major === npm.major &&
    rust.minor === npm.minor &&
    rust.patch === npm.patch &&
    rust.prerelease === npm.prerelease;
  if (!ok) {
    violations.push(
      `Plugin-Versionsabweichung (${slug}): ${rustName} ${rust.raw} (Cargo.lock) passt nicht zu ${npmName} ${npm.raw} (apps/desktop/package-lock.json) – erwartet wird Versionsgleichheit (Major.Minor.Patch).`,
    );
  }
  return { slug, rustName, npmName, rust: rust.raw, npm: npm.raw, ok };
}

export function evaluateTauriParity(cargoPackages, npmPackages, extraPluginSlugs = []) {
  const violations = [];
  const core = checkCoreParity(cargoPackages, npmPackages, violations);
  const pluginSlugs = collectPluginSlugs(npmPackages, extraPluginSlugs);
  const plugins = pluginSlugs.map((slug) =>
    checkPluginParity(slug, cargoPackages, npmPackages, violations),
  );

  return {
    ok: violations.length === 0,
    core,
    plugins,
    violations,
  };
}

export function formatParityReport(result) {
  if (!result.ok) {
    return ['Tauri-v2-Versionsparität verletzt:', ...result.violations.map((v) => `- ${v}`)].join(
      '\n',
    );
  }

  const lines = [
    'Tauri-v2-Versionsparität OK:',
    `- Core (Major.Minor): tauri ${result.core.rust} ↔ @tauri-apps/api ${result.core.npm}`,
  ];
  if (result.plugins.length === 0) {
    lines.push('- Plugins: keine @tauri-apps/plugin-*-Pakete gefunden');
  } else {
    for (const plugin of result.plugins) {
      lines.push(
        `- Plugin ${plugin.slug} (exakt): ${plugin.rustName} ${plugin.rust} ↔ ${plugin.npmName} ${plugin.npm}`,
      );
    }
  }
  return lines.join('\n');
}

function readLockFile(filePath, label) {
  try {
    return fs.readFileSync(filePath, 'utf8');
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err);
    throw new Error(`${label} konnte nicht gelesen werden (${filePath}): ${message}`, {
      cause: err,
    });
  }
}

export function checkTauriParityFiles({
  cargoLockPath = DEFAULT_CARGO_LOCK_PATH,
  packageLockPath = DEFAULT_PACKAGE_LOCK_PATH,
} = {}) {
  const cargoContent = readLockFile(cargoLockPath, 'Cargo.lock');
  const packageContent = readLockFile(packageLockPath, 'apps/desktop/package-lock.json');

  const cargoPackages = parseCargoLock(cargoContent);
  const { packages: npmPackages, declaredPluginSlugs } = parsePackageLock(packageContent);

  return evaluateTauriParity(cargoPackages, npmPackages, declaredPluginSlugs);
}

export function main(argv = process.argv.slice(2)) {
  const options = parseCliOptions(argv);
  const result = checkTauriParityFiles(options);
  if (result.ok) {
    console.log(formatParityReport(result));
  } else {
    console.error(formatParityReport(result));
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
