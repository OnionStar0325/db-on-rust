// ESLint (flat config): JS/TS 권장 규칙 + React hooks 규칙
import js from '@eslint/js';
import tseslint from 'typescript-eslint';
import reactHooks from 'eslint-plugin-react-hooks';
import globals from 'globals';

export default tseslint.config(
  { ignores: ['dist/**', 'node_modules/**'] },
  js.configs.recommended,
  ...tseslint.configs.recommended,
  {
    files: ['src/**/*.{ts,tsx}'],
    languageOptions: { globals: globals.browser },
    plugins: { 'react-hooks': reactHooks },
    rules: {
      ...reactHooks.configs.recommended.rules,
      // Monaco 객체 등 타입이 없는 곳이 남아 있어 경고로 둔다 (CI 는 오류만 막는다)
      '@typescript-eslint/no-explicit-any': 'warn',
    },
  },
);
