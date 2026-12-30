// Whether there is a network, as the webview tells it, and the server answers, as the engine does.
// Losing either is said after five seconds in a row; getting them back, at once.
import { api } from '../../lib/api';

const GRACE_MS = 5000;
const ASK_MS = 5000;

/** To be made while a component starts. */
export function network() {
  let online = $state(true);
  $effect(() => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    let net = true;
    let server = true;
    const look = () => {
      if (net && server) {
        clearTimeout(timer);
        timer = undefined;
        online = true;
      } else timer ??= setTimeout(() => (online = false), GRACE_MS);
    };
    const lost = () => {
      net = false;
      look();
    };
    const back = () => {
      net = true;
      look();
    };
    window.addEventListener('offline', lost);
    window.addEventListener('online', back);
    if (!navigator.onLine) lost();
    const asking = setInterval(() => {
      // An engine that does not answer says nothing about the server.
      void api.diagnostics().then(
        (now) => {
          server = now.relayConnected !== false;
          look();
        },
        () => {},
      );
    }, ASK_MS);
    return () => {
      clearInterval(asking);
      clearTimeout(timer);
      window.removeEventListener('offline', lost);
      window.removeEventListener('online', back);
    };
  });
  return {
    get online() {
      return online;
    },
  };
}
