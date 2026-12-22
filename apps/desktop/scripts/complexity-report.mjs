import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { ESLint } from 'eslint';
import { FRONTEND_COMPLEXITY_LIMITS } from '../eslint.config.js';

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const desktopRoot = path.resolve(scriptDir, '..');
const repoRoot = path.resolve(desktopRoot, '..', '..');

function toRepoRelative(filePath) {
  return path.relative(repoRoot, filePath).replaceAll('\\', '/');
}

function parseComplexityMessage(message) {
  const match = /^(.*?) has a complexity of (\d+)\./.exec(message);
  if (!match) return null;
  return { name: match[1].trim(), cc: Number(match[2]) };
}

function parseDepthMessage(message) {
  const match = /nested too deeply \((\d+)\)\./.exec(message);
  return match ? Number(match[1]) : null;
}

function parseLinesMessage(message) {
  const match = /^(.*?) has too many lines \((\d+)\)\./.exec(message);
  if (!match) return null;
  return { name: match[1].trim(), lines: Number(match[2]) };
}

export function parseCliOptions(argv) {
  let check = false;
  const unknown = [];
  for (const arg of argv) {
    if (arg === '--check') {
      check = true;
    } else {
      unknown.push(arg);
    }
  }
  if (unknown.length > 0) {
    throw new Error(`Unbekannte Option(en): ${unknown.join(', ')} (erlaubt: --check)`);
  }
  return { check };
}

export function collectMetrics(results) {
  const functions = [];
  const fatalErrors = [];
  let maxDepth = { depth: 0, file: '', line: 0 };
  let longestFn = { lines: 0, file: '', line: 0, name: '' };

  for (const result of results) {
    const file = toRepoRelative(result.filePath);
    for (const msg of result.messages) {
      if (msg.fatal) {
        fatalErrors.push({ file, line: msg.line ?? 0, message: msg.message });
      } else if (msg.ruleId === 'complexity') {
        const parsed = parseComplexityMessage(msg.message);
        if (parsed) {
          functions.push({ file, line: msg.line ?? 0, name: parsed.name, cc: parsed.cc });
        }
      } else if (msg.ruleId === 'max-depth') {
        const depth = parseDepthMessage(msg.message);
        if (depth !== null && depth > maxDepth.depth) {
          maxDepth = { depth, file, line: msg.line ?? 0 };
        }
      } else if (msg.ruleId === 'max-lines-per-function') {
        const parsed = parseLinesMessage(msg.message);
        if (parsed && parsed.lines > longestFn.lines) {
          longestFn = { lines: parsed.lines, file, line: msg.line ?? 0, name: parsed.name };
        }
      }
    }
  }

  return { functions, maxDepth, longestFn, fatalErrors };
}

export function computeModuleAverages(functions) {
  const grouped = new Map();
  for (const fn of functions) {
    const current = grouped.get(fn.file) ?? { sum: 0, count: 0 };
    current.sum += fn.cc;
    current.count += 1;
    grouped.set(fn.file, current);
  }
  return [...grouped.entries()]
    .map(([file, { sum, count }]) => ({ file, sum, count, avg: sum / count }))
    .sort((a, b) => a.file.localeCompare(b.file));
}

export function computeWorstModule(moduleAverages) {
  let worst = { file: '-', sum: 0, count: 0, avg: 0 };
  for (const mod of moduleAverages) {
    if (mod.avg > worst.avg) {
      worst = mod;
    }
  }
  return worst;
}

export function buildComplexitySummary(results) {
  const { functions, maxDepth, longestFn, fatalErrors } = collectMetrics(results);

  if (functions.length === 0) {
    const detail =
      fatalErrors.length > 0
        ? ` Parse-Fehler:\n${fatalErrors.map((err) => `  ${err.file}:${err.line}: ${err.message}`).join('\n')}`
        : '';
    throw new Error(
      `Keine Funktionen gemessen – bitte ESLint-Konfiguration und Meldungsformat prüfen.${detail}`,
    );
  }

  functions.sort((a, b) => b.cc - a.cc || a.file.localeCompare(b.file) || a.line - b.line);
  const totalCc = functions.reduce((acc, item) => acc + item.cc, 0);
  const avgCc = totalCc / functions.length;
  const moduleAverages = computeModuleAverages(functions);
  const worstModule = computeWorstModule(moduleAverages);

  return { functions, maxDepth, longestFn, fatalErrors, avgCc, moduleAverages, worstModule };
}

export function formatLimit(value) {
  return Number.isInteger(value) ? value.toFixed(1) : String(value);
}

export function formatComplexityReport(summary, limits = FRONTEND_COMPLEXITY_LIMITS) {
  const { functions, maxDepth, longestFn, avgCc, worstModule } = summary;
  const { maxComplexity, maxDepth: depthLimit, maxLinesPerFunction } = limits;
  const lines = [
    `Funktionen gesamt: ${functions.length} | Einzelmax CC: ${functions[0].cc} (Grenze ${maxComplexity})`,
    `Max. Verschachtelungstiefe: ${maxDepth.depth} (Grenze ${depthLimit})` +
      (maxDepth.file ? ` in ${maxDepth.file}:${maxDepth.line}` : '') +
      ` | Längste Funktion: ${longestFn.lines} Zeilen (Grenze ${maxLinesPerFunction})` +
      (longestFn.file ? ` in ${longestFn.file}:${longestFn.line}` : ''),
    'Top 8 Funktionen (CC):',
    ...functions
      .slice(0, 8)
      .map((item) => `  CC ${String(item.cc).padStart(2)}  ${item.file}:${item.line} ${item.name}`),
    `Gesamtdurchschnitt CC: ${avgCc.toFixed(2)} (Grenze ${formatLimit(limits.maxAverageCc)})`,
    `Schlechtestes Modul: ${worstModule.avg.toFixed(2)} in ${worstModule.file} (Grenze ${formatLimit(limits.maxModuleAverageCc)})`,
  ];
  return lines.join('\n');
}

export function evaluateComplexityLimits(summary, limits = FRONTEND_COMPLEXITY_LIMITS) {
  const violations = [];

  if (summary.fatalErrors.length > 0) {
    const details = summary.fatalErrors.map((err) => `  ${err.file}:${err.line}: ${err.message}`);
    violations.push(`Parse-Fehler beim Messen der Komplexität:\n${details.join('\n')}`);
  }

  const ccOffenders = summary.functions.filter((fn) => fn.cc > limits.maxComplexity);
  if (ccOffenders.length > 0) {
    const details = ccOffenders.map(
      (fn) => `  ${fn.file}:${fn.line}: ${fn.name} — CC ${fn.cc} (erlaubt bis ${limits.maxComplexity})`,
    );
    violations.push(`Zyklomatische Komplexität einzelner Funktionen zu hoch:\n${details.join('\n')}`);
  }

  if (summary.maxDepth.depth > limits.maxDepth) {
    const location = summary.maxDepth.file
      ? ` in ${summary.maxDepth.file}:${summary.maxDepth.line}`
      : '';
    violations.push(
      `Maximale Verschachtelungstiefe ${summary.maxDepth.depth}${location} übersteigt Grenze ${limits.maxDepth}`,
    );
  }

  if (summary.longestFn.lines > limits.maxLinesPerFunction) {
    const location = summary.longestFn.file
      ? ` in ${summary.longestFn.file}:${summary.longestFn.line}`
      : '';
    violations.push(
      `Längste Funktion ${summary.longestFn.name} (${summary.longestFn.lines} Zeilen${location}) übersteigt Grenze ${limits.maxLinesPerFunction}`,
    );
  }

  if (summary.avgCc > limits.maxAverageCc) {
    violations.push(
      `Gesamtdurchschnitt CC ${summary.avgCc.toFixed(2)} übersteigt Grenze ${formatLimit(limits.maxAverageCc)}`,
    );
  }

  const moduleOffenders = summary.moduleAverages.filter((mod) => mod.avg > limits.maxModuleAverageCc);
  if (moduleOffenders.length > 0) {
    const details = moduleOffenders.map(
      (mod) =>
        `  ${mod.file}: Durchschnitt CC ${mod.avg.toFixed(2)} (erlaubt bis ${formatLimit(limits.maxModuleAverageCc)})`,
    );
    violations.push(`Moduldurchschnitt der zyklomatischen Komplexität zu hoch:\n${details.join('\n')}`);
  }

  return violations;
}

export async function main(argv = process.argv.slice(2)) {
  const options = parseCliOptions(argv);
  const eslint = new ESLint({
    cwd: desktopRoot,
    overrideConfig: [
      {
        files: ['src/**/*.{ts,svelte}'],
        ignores: ['src/**/*.test.ts', 'src/test/**'],
        rules: {
          complexity: ['warn', { max: 0 }],
          'max-depth': ['warn', 0],
          'max-lines-per-function': [
            'warn',
            { max: 0, skipBlankLines: true, skipComments: true },
          ],
        },
      },
    ],
  });

  const results = await eslint.lintFiles(['src/**/*.{ts,svelte}']);
  const summary = buildComplexitySummary(results);
  console.log(formatComplexityReport(summary, FRONTEND_COMPLEXITY_LIMITS));

  if (options.check) {
    const violations = evaluateComplexityLimits(summary, FRONTEND_COMPLEXITY_LIMITS);
    if (violations.length > 0) {
      console.error('\nFrontend-Komplexitätsgrenzen verletzt:\n' + violations.join('\n'));
      process.exitCode = 1;
    }
  }
}

const isMainModule =
  Boolean(process.argv[1]) &&
  path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);

if (isMainModule) {
  main().catch((err) => {
    console.error(err);
    process.exitCode = 1;
  });
}
