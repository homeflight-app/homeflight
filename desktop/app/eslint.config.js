import svelte from 'eslint-plugin-svelte';
import tseslint from 'typescript-eslint';

const ts = tseslint.configs.recommended.map((config) => ({
  ...config,
  files: ['**/*.ts'],
}));

const tsInSvelte = {
  files: ['**/*.svelte'],
  languageOptions: {
    parserOptions: {
      parser: tseslint.parser,
    },
  },
  plugins: {
    '@typescript-eslint': tseslint.plugin,
  },
  rules: {
    ...tseslint.configs.recommended[1].rules,
    ...tseslint.configs.recommended[2].rules,
  },
};

export default [
  ...svelte.configs['flat/recommended'],
  ...svelte.configs['flat/prettier'],
  ...ts,
  tsInSvelte,
  {
    ignores: ['dist/', 'node_modules/', 'src-tauri/'],
  },
];
