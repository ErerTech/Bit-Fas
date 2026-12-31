import { Banner } from './Banner';

/**
 * The release ships HTTP only. This notice is deliberately blunt: it must not
 * leave the impression that the LAN connection is private against eavesdroppers.
 */
export function SecurityNotice() {
  return (
    <Banner tone="warning" title="Local HTTP — not encrypted">
      <p>
        The phone page is served over plain HTTP on your local network. Files are not uploaded to
        any cloud, but anyone who can watch your Wi-Fi traffic could read them. Use Bit-Fast on a
        network you trust, and avoid confidential files on public or shared Wi-Fi.
      </p>
      <p className="mt-2">
        Bit-Fast does not open ports on your router and never uses UPnP or port forwarding.
      </p>
    </Banner>
  );
}
