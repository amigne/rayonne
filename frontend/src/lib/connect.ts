// An assistant that wants to connect opens this page of the interface, with what it asks for
// in the address. See docs/mcp.md.
import type { Right } from './tokens';

export const CONNECT_PATH = '/oauth/authorize';

export interface ConnectRequest {
  name: string;
  domain: string;
  /** Where the answer goes. Null for an application of this computer. */
  destination: string | null;
  /** What the assistant would like to have. */
  asked: Right[];
  /** All that an assistant can have. */
  rights: Right[];
  /** What is wrong with the request, and the address that tells the assistant. */
  refused: { reason: string; redirect: string } | null;
}

/** Whether assistants can connect that way, or why not. */
export type SignIn = 'on' | 'off' | 'mcp_off' | 'no_address';

/** What the assistant wrote in the address, or null on another page. */
export function askedIn(address: { pathname: string; search: string }) {
  if (address.pathname !== CONNECT_PATH) return null;
  return Object.fromEntries(new URLSearchParams(address.search));
}

/** What changes nothing, and gives no file away. The rest is chosen with care. */
export const SAFE: readonly Right[] = ['catalogue', 'read_online'];
