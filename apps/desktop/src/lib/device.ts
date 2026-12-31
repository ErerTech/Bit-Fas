// Stable per-browser identity used for pairing and for resuming uploads.

const DEVICE_KEY_STORAGE = 'bitfast.device_key';
const DEVICE_NAME_STORAGE = 'bitfast.device_name';

function randomKey(): string {
  const cryptoObj = globalThis.crypto;
  if (cryptoObj && typeof cryptoObj.randomUUID === 'function') {
    return cryptoObj.randomUUID().replace(/-/g, '');
  }
  if (cryptoObj && typeof cryptoObj.getRandomValues === 'function') {
    const bytes = new Uint8Array(16);
    cryptoObj.getRandomValues(bytes);
    return [...bytes].map((byte) => byte.toString(16).padStart(2, '0')).join('');
  }
  // Last resort: still 32 hex characters, just not cryptographically random.
  return Array.from({ length: 32 }, () => Math.floor(Math.random() * 16).toString(16)).join('');
}

function storage(): Storage | null {
  try {
    return globalThis.localStorage ?? null;
  } catch {
    return null;
  }
}

/** Persistent browser key so a resume maps back to this device. */
export function getDeviceKey(): string {
  const store = storage();
  const existing = store?.getItem(DEVICE_KEY_STORAGE);
  if (existing && existing.length >= 8) return existing;
  const key = randomKey();
  store?.setItem(DEVICE_KEY_STORAGE, key);
  return key;
}

/** Best-effort device label, editable by the user. */
export function guessDeviceName(): string {
  const ua = typeof navigator === 'undefined' ? '' : navigator.userAgent;
  if (/iPhone/i.test(ua)) return 'iPhone';
  if (/iPad/i.test(ua)) return 'iPad';
  if (/Android/i.test(ua)) return 'Android phone';
  if (/Macintosh/i.test(ua)) return 'Mac';
  if (/Windows/i.test(ua)) return 'Windows PC';
  return 'This device';
}

export function getDeviceName(): string {
  const store = storage();
  return store?.getItem(DEVICE_NAME_STORAGE) || guessDeviceName();
}

export function setDeviceName(name: string): void {
  storage()?.setItem(DEVICE_NAME_STORAGE, name.trim().slice(0, 48));
}

export function guessPlatform(): string {
  const ua = typeof navigator === 'undefined' ? '' : navigator.userAgent;
  if (/iPhone|iPad|iPod/i.test(ua)) return 'ios';
  if (/Android/i.test(ua)) return 'android';
  if (/Macintosh/i.test(ua)) return 'macos';
  if (/Windows/i.test(ua)) return 'windows';
  if (/Linux/i.test(ua)) return 'linux';
  return 'unknown';
}

/**
 * Read the pairing code from the URL fragment (`#p=CODE`).
 *
 * Fragments are never sent to the server, so the code stays out of request
 * logs. It is also never written to localStorage.
 */
export function pairingCodeFromHash(hash: string): string | null {
  const raw = hash.startsWith('#') ? hash.slice(1) : hash;
  if (!raw) return null;
  const params = new URLSearchParams(raw);
  const code = params.get('p') ?? params.get('code');
  if (!code) return null;
  const cleaned = code.trim().toUpperCase();
  return cleaned.length >= 6 ? cleaned : null;
}

/** Remove the code from the visible URL once pairing succeeded. */
export function clearHashWithoutReload(): void {
  if (typeof history === 'undefined') return;
  if (!globalThis.location?.hash) return;
  history.replaceState(null, '', globalThis.location.pathname + globalThis.location.search);
}
