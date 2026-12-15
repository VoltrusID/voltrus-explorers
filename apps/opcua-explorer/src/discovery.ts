/** Discovery helpers without UI imports (unit-tested). */

/** One endpoint as GetEndpoints returns it. */
export interface EndpointUrls {
  /** The endpoint at the host and port typed in the discovery URL (the one this computer can reach). */
  url: string;
  /** The endpoint URL as the server advertises it, often with its own computer name. */
  advertised_url?: string;
}

/** The host of an opc.tcp:// URL ("" when it has none). */
export function hostOf(url: string): string {
  const m = /^opc\.tcp:\/\/(\[[^\]]*\]|[^:/]*)/i.exec(url.trim());
  return m ? m[1]!.toLowerCase() : "";
}

/** The note shown when the server calls itself by another host name than the one typed. */
export function renamedNote(endpoints: EndpointUrls[]): string | null {
  const e = endpoints.find((x) => x.advertised_url && hostOf(x.advertised_url) !== hostOf(x.url));
  if (!e) return null;
  return `The server calls itself “${hostOf(e.advertised_url!)}”. The endpoints keep the address you typed (${hostOf(e.url)}), which this computer can reach.`;
}

