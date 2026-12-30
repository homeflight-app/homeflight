// The theme chosen on this device. `public/theme.js` turns it into the colours.
export type Theme = 'system' | 'light' | 'dark' | 'night';

const KEY = 'hf.theme';

function kept(): Theme {
  const value = localStorage.getItem(KEY);
  return value === 'light' || value === 'dark' || value === 'night' ? value : 'system';
}

export const theme = $state({ chosen: kept() });

export function chooseTheme(chosen: Theme): void {
  if (chosen === 'system') localStorage.removeItem(KEY);
  else localStorage.setItem(KEY, chosen);
  theme.chosen = chosen;
  dispatchEvent(new Event('hf-theme'));
}
