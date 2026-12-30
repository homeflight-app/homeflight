// Before the first paint, and again on every change: the theme chosen in Settings, or else the
// system's. A plain script in <head>: the app's modules run too late. app.css reads `data-theme`.
(() => {
  const system = matchMedia('(prefers-color-scheme: dark)');
  const apply = () => {
    const chosen = localStorage.getItem('hf.theme');
    const byHand = ['light', 'dark', 'night'].includes(chosen);
    document.documentElement.dataset.theme = byHand ? chosen : system.matches ? 'dark' : 'light';
  };
  system.addEventListener('change', apply);
  addEventListener('hf-theme', apply);
  apply();
})();
