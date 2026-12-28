import js from '@eslint/js';
import svelte from 'eslint-plugin-svelte';
import globals from 'globals';
import tseslint from 'typescript-eslint';
import svelteConfig from './svelte.config.js';

/**
 * Gemeinsame Komplexitäts- und Struktur-Grenzwerte für produktiven TypeScript-/Svelte-Code
 * (Single Source of Truth für ESLint und `scripts/complexity-report.mjs`).
 */
export const FRONTEND_COMPLEXITY_LIMITS = {
  maxComplexity: 7,
  maxDepth: 2,
  maxLinesPerFunction: 40,
  maxAverageCc: 2.01,
  maxModuleAverageCc: 3.6,
};

export default [
  {
    ignores: ['dist/**', 'node_modules/**', 'src-tauri/**'],
  },
  js.configs.recommended,
  ...tseslint.configs.recommended,
  ...svelte.configs.recommended,
  {
    files: ['src/**/*.{js,ts,svelte}'],
    languageOptions: {
      globals: {
        ...globals.browser,
        ...globals.es2022,
        __APP_VERSION__: 'readonly',
      },
    },
  },
  {
    files: ['*.config.{js,ts}', 'scripts/**/*.mjs'],
    languageOptions: {
      globals: {
        ...globals.node,
        ...globals.es2022,
      },
    },
  },
  {
    files: ['**/*.svelte', '**/*.svelte.ts'],
    languageOptions: {
      parserOptions: {
        projectService: false,
        extraFileExtensions: ['.svelte'],
        parser: tseslint.parser,
        svelteConfig,
      },
    },
  },
  {
    rules: {
      '@typescript-eslint/no-unused-vars': [
        'error',
        { argsIgnorePattern: '^_', varsIgnorePattern: '^_' },
      ],
    },
  },
  {
    files: ['src/**/*.{ts,svelte}'],
    ignores: ['src/**/*.test.ts', 'src/test/**'],
    rules: {
      complexity: ['error', { max: FRONTEND_COMPLEXITY_LIMITS.maxComplexity }],
      'max-depth': ['error', FRONTEND_COMPLEXITY_LIMITS.maxDepth],
      'max-lines-per-function': [
        'error',
        {
          max: FRONTEND_COMPLEXITY_LIMITS.maxLinesPerFunction,
          skipBlankLines: true,
          skipComments: true,
        },
      ],
    },
  },
];
