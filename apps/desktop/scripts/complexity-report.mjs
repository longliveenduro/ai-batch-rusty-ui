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

function collectMetrics(results) {
  const functions = [];
  let maxDepth = { depth: 0, file: '', line: 0 };
  let longestFn = { lines: 0, file: '', line: 0, name: '' };

  for (const result of results) {
    const file = toRepoRelative(result.filePath);
    for (const msg of result.messages) {
      if (msg.ruleId === 'complexity') {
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

  return { functions, maxDepth, longestFn };
}

function computeWorstModule(functions) {
  const grouped = new Map();
  for (const fn of functions) {
    const current = grouped.get(fn.file) ?? { sum: 0, count: 0 };
    current.sum += fn.cc;
    current.count += 1;
    grouped.set(fn.file, current);
  }
  let worst = { file: '-', avg: 0 };
  for (const [file, { sum, count }] of grouped) {
    const avg = sum / count;
    if (avg > worst.avg) {
      worst = { file, avg };
    }
  }
  return worst;
}

async function main() {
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
  const { functions, maxDepth, longestFn } = collectMetrics(results);

  if (functions.length === 0) {
    throw new Error(
      'Keine Funktionen gemessen – bitte ESLint-Konfiguration und Meldungsformat prüfen.',
    );
  }

  functions.sort((a, b) => b.cc - a.cc || a.file.localeCompare(b.file) || a.line - b.line);
  const totalCc = functions.reduce((acc, item) => acc + item.cc, 0);
  const avgCc = totalCc / functions.length;
  const worstModule = computeWorstModule(functions);
  const { maxComplexity, maxDepth: depthLimit, maxLinesPerFunction } = FRONTEND_COMPLEXITY_LIMITS;

  console.log(
    `Funktionen gesamt: ${functions.length} | Einzelmax CC: ${functions[0].cc} (Grenze ${maxComplexity})`,
  );
  console.log(
    `Max. Verschachtelungstiefe: ${maxDepth.depth} (Grenze ${depthLimit})` +
      (maxDepth.file ? ` in ${maxDepth.file}:${maxDepth.line}` : '') +
      ` | Längste Funktion: ${longestFn.lines} Zeilen (Grenze ${maxLinesPerFunction})` +
      (longestFn.file ? ` in ${longestFn.file}:${longestFn.line}` : ''),
  );
  console.log('Top 8 Funktionen (CC):');
  for (const item of functions.slice(0, 8)) {
    console.log(`  CC ${String(item.cc).padStart(2)}  ${item.file}:${item.line} ${item.name}`);
  }
  console.log(`Gesamtdurchschnitt CC: ${avgCc.toFixed(2)}`);
  console.log(`Schlechtestes Modul: ${worstModule.avg.toFixed(2)} in ${worstModule.file}`);
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
