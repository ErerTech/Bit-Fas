import { Banner } from './Banner';

/**
 * Two transports exist and the wording must not blur them: browsers get plain
 * HTTP (unencrypted, no way to pin a self-signed certificate), while the native
 * mobile app gets TLS 1.3 pinned to the fingerprint in the QR code. This notice
 * is deliberately blunt about the browser mode.
 */
export function SecurityNotice() {
  return (
    <Banner tone="warning" title="Phone browsers use plain HTTP">
      <p>
        The phone web page is served over plain HTTP on your local network. Files are not uploaded to
        any cloud, but anyone who can watch your Wi-Fi traffic could read them. Use Bit-Fast on a
        network you trust, and avoid confidential files on public or shared Wi-Fi.
      </p>
      <p className="mt-2">
        The Bit-Fast mobile app is different: it connects over TLS 1.3 and pins the session
        certificate fingerprint carried in the QR code. Start a session with “Serve this session
        encrypted” to use it. Bit-Fast never opens ports on your router and never uses UPnP or port
        forwarding.
      </p>
    </Banner>
  );
}
