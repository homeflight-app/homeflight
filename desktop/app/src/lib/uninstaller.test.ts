import { expect, it } from 'vitest';
import hooks from '../../src-tauri/windows/hooks.nsh?raw';

// Kept after an uninstall that leaves the data, the key is what reads that data again; removed with
// the data, nothing is left behind.
it('the_key_is_removed_with_the_data_and_only_then', () => {
  const code = hooks
    .split('\n')
    .map((line) => line.trim())
    .filter((line) => !line.startsWith(';'));
  const removals = code.flatMap((line, at) => (line.includes('CredDeleteW') ? [at] : []));
  // The key, and the damaged one that starting over puts aside.
  expect(removals).toHaveLength(2);
  const [at, last] = removals;
  expect(last).toBe(at! + 1);
  expect(code[at! - 1]).toBe('${If} $DeleteAppDataCheckboxState = 1');
  expect(code[last! + 1]).toBe('${EndIf}');
});

const installer = import.meta.glob('../../src-tauri/windows/languages/{Spanish,English}.nsh', {
  query: '?raw',
  import: 'default',
  eager: true,
});

// The app's voice: no usted, no shouting, nothing "killed".
it('the_installer_speaks_as_the_app_does', () => {
  expect(Object.keys(installer)).toHaveLength(2);
  for (const text of Object.values(installer) as string[]) {
    expect(text).not.toMatch(
      /¡|!(?!macro)|Por favor|\b(Seleccione|Elija|Pulse|ciérrelo|Intente)\b/,
    );
    expect(text).not.toMatch(/\bkill\b|\busted\b/i);
  }
});
