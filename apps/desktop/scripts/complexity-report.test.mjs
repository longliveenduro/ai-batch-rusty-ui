import { spawnSync } from 'node:child_process';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it, vi } from 'vitest';

const TEST_LIMITS = {
  maxComplexity: 7,
  maxDepth: 2,
  maxLinesPerFunction: 40,
  maxAverageCc: 2.2,
  maxModuleAverageCc: 3.6,
};

vi.mock('../eslint.config.js', () => ({
  FRONTEND_COMPLEXITY_LIMITS: TEST_LIMITS,
}));

const {
  buildComplexitySummary,
  computeModuleAverages,
  computeWorstModule,
  evaluateComplexityLimits,
  formatComplexityReport,
  parseCliOptions,
} = await import('./complexity-report.mjs');

const testDir = path.dirname(fileURLToPath(import.meta.url));
const scriptPath = path.resolve(testDir, 'complexity-report.mjs');
const desktopRoot = path.resolve(testDir, '..');

function makeSummary(overrides = {}) {
  const functions = overrides.functions ?? [
    { file: 'apps/desktop/src/lib/a.ts', line: 10, name: "Function 'alpha'", cc: 2 },
  ];
  const moduleAverages = overrides.moduleAverages ?? computeModuleAverages(functions);
  const avgCc =
    overrides.avgCc ?? functions.reduce((acc, item) => acc + item.cc, 0) / functions.length;
  return {
    functions,
    maxDepth: overrides.maxDepth ?? { depth: 2, file: 'apps/desktop/src/lib/a.ts', line: 12 },
    longestFn: overrides.longestFn ?? {
      lines: 20,
      file: 'apps/desktop/src/lib/a.ts',
      line: 10,
      name: "Function 'alpha'",
    },
    fatalErrors: overrides.fatalErrors ?? [],
    avgCc,
    moduleAverages,
    worstModule: overrides.worstModule ?? computeWorstModule(moduleAverages),
  };
}

describe('complexity-report', () => {
  it('parst CLI-Optionen und weist unbekannte Optionen auf Deutsch zurück', () => {
    expect(parseCliOptions([])).toEqual({ check: false });
    expect(parseCliOptions(['--check'])).toEqual({ check: true });
    expect(() => parseCliOptions(['--unbekannt'])).toThrow(
      'Unbekannte Option(en): --unbekannt (erlaubt: --check)',
    );
  });

  it('berechnet Moduldurchschnitte deterministisch sortiert und ermittelt das schlechteste Modul', () => {
    const averages = computeModuleAverages([
      { file: 'b.ts', line: 1, name: 'f1', cc: 4 },
      { file: 'a.ts', line: 1, name: 'f2', cc: 1 },
      { file: 'a.ts', line: 5, name: 'f3', cc: 3 },
      { file: 'c.ts', line: 1, name: 'f4', cc: 4 },
    ]);

    expect(averages).toEqual([
      { file: 'a.ts', sum: 4, count: 2, avg: 2 },
      { file: 'b.ts', sum: 4, count: 1, avg: 4 },
      { file: 'c.ts', sum: 4, count: 1, avg: 4 },
    ]);
    expect(computeWorstModule(averages)).toEqual({ file: 'b.ts', sum: 4, count: 1, avg: 4 });
    expect(computeWorstModule([])).toEqual({ file: '-', sum: 0, count: 0, avg: 0 });
  });

  it('akzeptiert exakte Grenzwerte ohne Verstöße', () => {
    const summary = makeSummary({
      functions: [
        { file: 'apps/desktop/src/lib/a.ts', line: 1, name: "Function 'maxOk'", cc: 7 },
      ],
      maxDepth: { depth: 2, file: 'apps/desktop/src/lib/a.ts', line: 5 },
      longestFn: {
        lines: 40,
        file: 'apps/desktop/src/lib/a.ts',
        line: 1,
        name: "Function 'maxOk'",
      },
      avgCc: 2.2,
      moduleAverages: [
        { file: 'apps/desktop/src/lib/status.ts', sum: 18, count: 5, avg: 3.6 },
      ],
    });

    expect(evaluateComplexityLimits(summary, TEST_LIMITS)).toEqual([]);
  });

  it('meldet Gesamtdurchschnitts-Überschreitung auf Deutsch', () => {
    const summary = makeSummary({ avgCc: 2.21 });
    const violations = evaluateComplexityLimits(summary, TEST_LIMITS);
    expect(violations).toEqual(['Gesamtdurchschnitt CC 2.21 übersteigt Grenze 2.2']);
  });

  it('listet alle Module oberhalb der Moduldurchschnittsgrenze auf', () => {
    const summary = makeSummary({
      avgCc: 2.1,
      moduleAverages: [
        { file: 'apps/desktop/src/lib/alpha.ts', sum: 11, count: 3, avg: 11 / 3 },
        { file: 'apps/desktop/src/lib/ok.ts', sum: 4, count: 2, avg: 2 },
        { file: 'apps/desktop/src/lib/zeta.ts', sum: 15, count: 4, avg: 3.75 },
      ],
    });

    const violations = evaluateComplexityLimits(summary, TEST_LIMITS);
    expect(violations).toHaveLength(1);
    expect(violations[0]).toContain('Moduldurchschnitt der zyklomatischen Komplexität zu hoch:');
    expect(violations[0]).toContain(
      'apps/desktop/src/lib/alpha.ts: Durchschnitt CC 3.67 (erlaubt bis 3.6)',
    );
    expect(violations[0]).toContain(
      'apps/desktop/src/lib/zeta.ts: Durchschnitt CC 3.75 (erlaubt bis 3.6)',
    );
    expect(violations[0]).not.toContain('ok.ts');
  });

  it('meldet Einzel-CC, Verschachtelungstiefe, Funktionslänge und Parse-Fehler', () => {
    const summary = makeSummary({
      functions: [
        { file: 'apps/desktop/src/lib/a.ts', line: 10, name: "Function 'boom'", cc: 8 },
      ],
      maxDepth: { depth: 3, file: 'apps/desktop/src/lib/a.ts', line: 15 },
      longestFn: {
        lines: 41,
        file: 'apps/desktop/src/lib/a.ts',
        line: 10,
        name: "Function 'boom'",
      },
      fatalErrors: [{ file: 'apps/desktop/src/lib/broken.ts', line: 3, message: 'Syntaxfehler' }],
      avgCc: 2.0,
      moduleAverages: [{ file: 'apps/desktop/src/lib/a.ts', sum: 2, count: 1, avg: 2.0 }],
    });

    const violations = evaluateComplexityLimits(summary, TEST_LIMITS);
    expect(violations).toHaveLength(4);
    expect(violations[0]).toContain('Parse-Fehler beim Messen der Komplexität:');
    expect(violations[0]).toContain('apps/desktop/src/lib/broken.ts:3: Syntaxfehler');
    expect(violations[1]).toContain(
      "apps/desktop/src/lib/a.ts:10: Function 'boom' — CC 8 (erlaubt bis 7)",
    );
    expect(violations[2]).toContain(
      'Maximale Verschachtelungstiefe 3 in apps/desktop/src/lib/a.ts:15 übersteigt Grenze 2',
    );
    expect(violations[3]).toContain(
      "Längste Funktion Function 'boom' (41 Zeilen in apps/desktop/src/lib/a.ts:10) übersteigt Grenze 40",
    );
  });

  it('formatiert den Bericht mit allen Grenzwerten inklusive Durchschnitts- und Modulgrenzen', () => {
    const summary = makeSummary({
      avgCc: 2.14,
      worstModule: { file: 'apps/desktop/src/lib/status.ts', sum: 18, count: 5, avg: 3.6 },
    });

    const report = formatComplexityReport(summary, TEST_LIMITS);
    expect(report).toContain('Max. Verschachtelungstiefe: 2 (Grenze 2)');
    expect(report).toContain('Gesamtdurchschnitt CC: 2.14 (Grenze 2.2)');
    expect(report).toContain(
      'Schlechtestes Modul: 3.60 in apps/desktop/src/lib/status.ts (Grenze 3.6)',
    );
  });

  it('verwirft leere Ergebnisse mit klarer Fehlermeldung inklusive Parse-Fehlern', () => {
    expect(() =>
      buildComplexitySummary([
        {
          filePath: path.resolve(desktopRoot, 'src/lib/broken.ts'),
          messages: [{ fatal: true, line: 4, message: 'Unexpected token' }],
        },
      ]),
    ).toThrow(/Keine Funktionen gemessen.*src\/lib\/broken\.ts:4: Unexpected token/s);
  });

  it('beendet die CLI bei unbekannter Option mit Exit-Code 1 und deutscher Fehlermeldung', () => {
    const result = spawnSync(process.execPath, [scriptPath, '--unknown'], {
      cwd: desktopRoot,
      encoding: 'utf8',
    });

    expect(result.status).toBe(1);
    expect(result.stderr).toContain('Unbekannte Option(en): --unknown (erlaubt: --check)');
  });
});
