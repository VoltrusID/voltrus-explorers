// The Voltrus console side of the Windows sign-in test (.github/workflows/voltrus-tools-windows-signin.yml):
// signs in to console.voltrus.id with the App Review account in a headless Chromium (Playwright) and approves
// the app's sign-in request, and keeps a grant of its own to remove what the test synced to the account.
//
//   node console.mjs authorize <authorize-url-file> <callback-out-file> <screenshot-dir>
//       Opens the app's authorize URL, signs in with the password, presses Allow, and writes the
//       voltrus-voltrus-tools://connect?code=… redirect to <callback-out-file> without following it.
//   node console.mjs grant <state-file>
//       Signs in with a PKCE grant of its own (client voltrus-tools) and records which voltrus-tools
//       connections the account already has (the baseline), with the tokens, in <state-file>.
//   node console.mjs cleanup <state-file> <report-file>
//       Deletes the account's voltrus-tools connections that are not in the baseline, lists again to confirm
//       none are left, revokes its own grant and deletes <state-file>. Signs in again if the grant is missing.
//
// Credentials come from APPREVIEW_EMAIL / APPREVIEW_PASSWORD. The password is only typed into the password
// field; screenshots are taken before it is typed and after the sign-in page is gone. On GitHub Actions every
// code, state and token this script handles is masked (::add-mask::) before anything could print it.
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { chromium } from 'playwright';

const BASE = (process.env.CONSOLE_BASE || 'https://console.voltrus.id').replace(/\/$/, '');
const CLIENT_ID = 'voltrus-tools';
const REDIRECT_URI = 'voltrus-voltrus-tools://connect';
const APP = 'voltrus-tools';
const DEVICE = 'GitHub Actions sign-in test (cleanup)';
const ACTIONS = process.env.GITHUB_ACTIONS === 'true';

const mask = (value) => {
  if (ACTIONS && value) console.log(`::add-mask::${value}`);
};
const fail = (message) => {
  console.error(`console.mjs: ${message}`);
  process.exit(1);
};
const env = (name) => process.env[name] || fail(`${name} is not set`);
const b64url = (buf) => buf.toString('base64').replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');

// Signs in on the console page the browser is on (when it asks) and approves the request; returns the
// redirect the console sends the browser to.
async function signInAndAllow(authorizeUrl, shots) {
  const email = env('APPREVIEW_EMAIL');
  const password = env('APPREVIEW_PASSWORD');
  const browser = await chromium.launch({ headless: true });
  try {
    const context = await browser.newContext({ locale: 'en-US', viewport: { width: 1100, height: 900 } });
    const page = await context.newPage();
    // The app's scheme is not followed: the request is aborted once its URL is known.
    let redirect = null;
    page.on('request', (req) => {
      if (req.url().toLowerCase().startsWith(`${REDIRECT_URI}`)) redirect = req.url();
    });
    const authorized = page.waitForResponse(
      (res) => res.url().startsWith(`${BASE}/api/connect/authorize`) && !res.url().includes('/preview') && res.request().method() === 'POST',
      { timeout: 120_000 },
    );
    await page.goto(authorizeUrl, { waitUntil: 'domcontentloaded' });

    const allow = page.getByRole('button', { name: /^(Allow|Izinkan)$/ });
    const emailField = page.locator('input[type="email"]');
    await Promise.race([
      allow.waitFor({ timeout: 60_000 }),
      emailField.waitFor({ timeout: 60_000 }),
    ]).catch(() => {});
    const blocked = await page.locator('text=/captcha|too many|rate.?limit|terlalu banyak/i').count();
    if (blocked) {
      if (shots) await page.screenshot({ path: path.join(shots, 'console-blocked.png') });
      fail('the console shows a captcha or rate limit: stopped (nothing is weakened or allowlisted)');
    }
    if (!(await allow.isVisible().catch(() => false))) {
      if (!(await page.locator('input[type="password"]').isVisible().catch(() => false))) {
        const toPassword = page.getByRole('button', { name: /^(Sign in with password|Masuk dengan password)$/ });
        if (await toPassword.isVisible().catch(() => false)) await toPassword.click();
      }
      await page.locator('input[type="password"]').waitFor({ timeout: 30_000 });
      if (shots) await page.screenshot({ path: path.join(shots, '03a-console-sign-in.png') });
      await emailField.fill(email);
      await page.locator('input[type="password"]').fill(password);
      await page.locator('input[type="password"]').press('Enter');
      // The password form must be gone before anything else is captured.
      await page.locator('input[type="password"]').waitFor({ state: 'detached', timeout: 60_000 }).catch(async () => {
        const error = (await page.locator('[role="alert"], .text-danger').allInnerTexts().catch(() => [])).join(' ').trim();
        await page.locator('input[type="password"]').fill('').catch(() => {});
        if (shots) await page.screenshot({ path: path.join(shots, 'console-sign-in-failed.png') });
        fail(`signing in to the console failed${error ? `: ${error}` : ''}`);
      });
    }
    await allow.waitFor({ timeout: 60_000 });
    if (shots) await page.screenshot({ path: path.join(shots, '03b-console-allow.png') });
    await allow.click();
    const res = await authorized;
    const body = await res.json().catch(() => ({}));
    const to = body.redirect_to || redirect;
    if (!to) fail(`no redirect after Allow (HTTP ${res.status()}${body.error ? `, ${body.error}` : ''})`);
    const url = new URL(to);
    mask(url.searchParams.get('code'));
    mask(url.searchParams.get('state'));
    mask(to);
    if (!to.startsWith(`${REDIRECT_URI}?`)) fail('the redirect is not the app\'s');
    if (url.searchParams.get('error')) fail(`the console refused: ${url.searchParams.get('error')}`);
    if (!url.searchParams.get('code')) fail('the redirect carries no code');
    await page.waitForTimeout(1500);
    if (shots) await page.screenshot({ path: path.join(shots, '03c-console-done.png') });
    return to;
  } finally {
    await browser.close();
  }
}

async function token(params) {
  const res = await fetch(`${BASE}/api/connect/token`, {
    method: 'POST',
    headers: { 'content-type': 'application/x-www-form-urlencoded' },
    body: new URLSearchParams(params),
  });
  const body = await res.json().catch(() => ({}));
  if (!res.ok || !body.access_token) fail(`token endpoint: HTTP ${res.status} ${body.error || ''}`);
  mask(body.access_token);
  mask(body.refresh_token);
  return body;
}

async function ownGrant() {
  const verifier = b64url(crypto.randomBytes(32));
  const challenge = b64url(crypto.createHash('sha256').update(verifier).digest());
  const state = b64url(crypto.randomBytes(24));
  mask(verifier);
  mask(state);
  const url = new URL(`${BASE}/connect/authorize`);
  url.search = new URLSearchParams({
    client_id: CLIENT_ID,
    redirect_uri: REDIRECT_URI,
    state,
    code_challenge: challenge,
    code_challenge_method: 'S256',
  }).toString();
  const callback = new URL(await signInAndAllow(url.toString(), null));
  if (callback.searchParams.get('state') !== state) fail('the redirect carries another state');
  const tokens = await token({
    grant_type: 'authorization_code',
    client_id: CLIENT_ID,
    code: callback.searchParams.get('code'),
    code_verifier: verifier,
    redirect_uri: REDIRECT_URI,
    device_name: DEVICE,
  });
  return { access: tokens.access_token, refresh: tokens.refresh_token };
}

async function api(state, method, pathname) {
  for (let attempt = 0; attempt < 2; attempt++) {
    const res = await fetch(`${BASE}${pathname}`, { method, headers: { authorization: `Bearer ${state.access}` } });
    if (res.status === 401 && attempt === 0 && state.refresh) {
      const t = await token({ grant_type: 'refresh_token', client_id: CLIENT_ID, refresh_token: state.refresh });
      state.access = t.access_token;
      state.refresh = t.refresh_token || state.refresh;
      continue;
    }
    const body = await res.json().catch(() => ({}));
    if (!res.ok) fail(`${method} ${pathname.split('?')[0]}: HTTP ${res.status} ${body.error || ''}`);
    return body;
  }
}

async function listOwn(state) {
  const items = [];
  let since = null;
  // A full read pages by cursor; stop when a page brings nothing new.
  for (let page = 0; page < 50; page++) {
    const q = new URLSearchParams({ app: APP });
    if (since !== null) q.set('since', String(since));
    const body = await api(state, 'GET', `/api/connect/profiles?${q}`);
    const batch = body.items || [];
    items.push(...batch);
    if (!batch.length || body.cursor === since) break;
    since = body.cursor;
  }
  const live = new Map();
  for (const p of items) {
    if (p.deleted) live.delete(p.id);
    else live.set(p.id, p);
  }
  return [...live.values()];
}

const [cmd, ...args] = process.argv.slice(2);
if (cmd === 'authorize') {
  const [urlFile, out, shots] = args;
  const authorizeUrl = fs.readFileSync(urlFile, 'utf8').trim();
  const u = new URL(authorizeUrl);
  mask(u.searchParams.get('state'));
  mask(u.searchParams.get('code_challenge'));
  if (u.origin !== BASE || u.pathname !== '/connect/authorize' || u.searchParams.get('client_id') !== CLIENT_ID) {
    fail(`not the console's authorize URL for ${CLIENT_ID} (${u.origin}${u.pathname})`);
  }
  fs.mkdirSync(shots, { recursive: true });
  const callback = await signInAndAllow(authorizeUrl, shots);
  fs.writeFileSync(out, callback);
  console.log('approved: the callback is ready for the app');
} else if (cmd === 'grant') {
  const [stateFile] = args;
  const state = await ownGrant();
  const baseline = await listOwn(state);
  fs.writeFileSync(stateFile, JSON.stringify({ ...state, baseline: baseline.map((p) => p.id) }), { mode: 0o600 });
  console.log(`cleanup grant ready; the account has ${baseline.length} voltrus-tools connection(s) before the test`);
} else if (cmd === 'cleanup') {
  const [stateFile, reportFile] = args;
  let state = fs.existsSync(stateFile) ? JSON.parse(fs.readFileSync(stateFile, 'utf8')) : null;
  if (state) {
    mask(state.access);
    mask(state.refresh);
  } else {
    console.log('no cleanup grant from the start of the run: signing in again (no baseline: nothing is deleted)');
    state = { ...(await ownGrant()), baseline: null };
  }
  const report = { before: null, deleted: [], left: [], baseline: state.baseline ? state.baseline.length : null };
  try {
    const now = await listOwn(state);
    report.before = now.length;
    if (state.baseline) {
      const keep = new Set(state.baseline);
      for (const p of now.filter((p) => !keep.has(p.id))) {
        await api(state, 'DELETE', `/api/connect/profiles/${encodeURIComponent(p.id)}`);
        report.deleted.push(p.name || p.id);
      }
      const after = await listOwn(state);
      report.left = after.filter((p) => !keep.has(p.id)).map((p) => p.name || p.id);
      report.after = after.length;
    } else {
      report.left = now.map((p) => p.name || p.id);
      report.after = now.length;
    }
  } finally {
    await fetch(`${BASE}/api/connect/revoke`, {
      method: 'POST',
      headers: { 'content-type': 'application/x-www-form-urlencoded' },
      body: new URLSearchParams({ token: state.refresh || '', client_id: CLIENT_ID }),
    }).catch(() => {});
    fs.rmSync(stateFile, { force: true });
  }
  fs.writeFileSync(reportFile, JSON.stringify(report, null, 2));
  console.log(`cleanup: deleted ${report.deleted.length} connection(s) the test synced (${report.deleted.join(', ') || 'none'}); ` +
    `${report.left.length} left; the account has ${report.after} (baseline ${report.baseline ?? 'unknown'})`);
  if (report.left.length && state.baseline) fail(`connections from the test are still on the account: ${report.left.join(', ')}`);
} else {
  fail('usage: console.mjs authorize|grant|cleanup …');
}
