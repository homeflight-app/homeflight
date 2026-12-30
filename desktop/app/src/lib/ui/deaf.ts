/** For how long buttons that come by themselves take no click and no key. */
export const DEAF_MS = 500;

/** Keeps the buttons in `node` from taking the click or the Enter that was meant for what was there. */
export function deaf(node: HTMLElement): () => void {
  node.inert = true;
  const timer = setTimeout(() => (node.inert = false), DEAF_MS);
  return () => {
    clearTimeout(timer);
    node.inert = false;
  };
}
