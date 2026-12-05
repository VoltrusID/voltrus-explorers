// The signed-in Voltrus account's StoreKit appAccountToken (its console user id, from /me), shared between
// the Connect sign-in and the Pro sheet, which sit in separate providers. A one-time Pro purchase made
// while signed in carries it, so the console can link the App Store buyer to the account.
let current: string | null = null;

export function setAppAccountToken(token: string | null | undefined) {
  current = token ?? null;
}

export function appAccountToken(): string | null {
  return current;
}
