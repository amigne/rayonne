import { spawn } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import { existsSync } from 'node:fs';
import { mkdir, mkdtemp, open, readFile, rm, writeFile } from 'node:fs/promises';
import { createServer as createSite } from 'node:http';
import { createServer, type AddressInfo } from 'node:net';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { Client } from 'pg';
import { documents } from './assistants';

const root = resolve(import.meta.dirname, '../..');
const target = process.env.CARGO_TARGET_DIR ?? join(root, 'backend/target');
const program = join(target, 'debug/rayonne');
const site = join(root, 'frontend/dist');

async function query(address: string, sql: string): Promise<void> {
  const client = new Client({ connectionString: address });
  await client.connect();
  try {
    await client.query(sql);
  } finally {
    await client.end();
  }
}

/** A port that nothing uses. */
function freePort(): Promise<number> {
  return new Promise((found, failed) => {
    const probe = createServer();
    probe.once('error', failed);
    probe.listen(0, '127.0.0.1', () => {
      const { port } = probe.address() as AddressInfo;
      probe.close(() => found(port));
    });
  });
}

/** The only book that the national library of these tests knows. */
export const KNOWN = { title: 'The Known Book', author: 'Ada Reader', publisher: 'Known Press' };

/** Stands in for the public sources: tests ask nothing of the real ones. */
async function library(): Promise<{ url: string; stop: () => void }> {
  const field = (tag: string, parts: Record<string, string>): string => {
    const inner = Object.entries(parts).map(
      ([c, text]) => `<subfield code="${c}">${text}</subfield>`,
    );
    return `<datafield tag="${tag}" ind1="1" ind2=" ">${inner.join('')}</datafield>`;
  };
  const [first, last] = KNOWN.author.split(' ');
  const record = `<record><leader>00000cam a2200000</leader>${[
    field('100', { a: '20000101d2001    ' }),
    field('101', { a: 'eng' }),
    field('200', { a: KNOWN.title }),
    field('210', { c: KNOWN.publisher }),
    field('700', { a: last, b: first, '4': '070' }),
  ].join('')}</record>`;
  const site = createSite((request, response) => {
    const known = decodeURIComponent(request.url ?? '')
      .replaceAll('+', ' ')
      .includes('Known Book');
    response.end(
      `<searchRetrieveResponse><records>${known ? record : ''}</records></searchRetrieveResponse>`,
    );
  });
  await new Promise<void>((done) => site.listen(0, '127.0.0.1', done));
  const { port } = site.address() as AddressInfo;
  return { url: `http://127.0.0.1:${port}`, stop: () => site.close() };
}

/**
 * Starts the real server on an empty database, for all tests. Gives what stops it
 * and removes everything.
 */
export default async function start(): Promise<() => Promise<void>> {
  const server = process.env.DATABASE_URL;
  if (!server) throw new Error('DATABASE_URL is not set: see AGENTS.md');
  for (const needed of [program, join(site, 'index.html')]) {
    if (!existsSync(needed)) throw new Error(`${needed} is missing: run pnpm run test:e2e`);
  }

  const database = `rayonne_e2e_${randomBytes(6).toString('hex')}`;
  const address = new URL(server);
  address.pathname = `/${database}`;
  const url = `http://127.0.0.1:${await freePort()}`;
  const email = 'admin@example.org';
  const password = randomBytes(16).toString('hex');

  await query(server, `CREATE DATABASE ${database}`);
  const folder = await mkdtemp(join(tmpdir(), 'rayonne-e2e-'));
  const calibre = join(folder, 'calibre');
  await mkdir(calibre);
  // The server looks for this file in the folders above too: this one keeps it from using
  // the settings of a developer, such as a real storage.
  await writeFile(join(folder, '.env'), '');
  const logFile = join(folder, 'server.log');
  const log = await open(logFile, 'w');
  // Only what is given here, so that the settings of the developer do not matter.
  const running = spawn(program, [], {
    cwd: folder,
    env: {
      PATH: process.env.PATH,
      RAYONNE_PPOCR_DIR: process.env.RAYONNE_PPOCR_DIR,
      DATABASE_URL: address.href,
      RAYONNE_ADMIN_EMAIL: email,
      RAYONNE_ADMIN_PASSWORD: password,
      RAYONNE_BIND: new URL(url).host,
      RAYONNE_CALIBRE_DIR: calibre,
      RAYONNE_MASTER_KEY: randomBytes(32).toString('hex'),
      RAYONNE_STATIC_DIR: site,
      RAYONNE_STORAGE_DIR: join(folder, 'objects'),
      RAYONNE_PUBLIC_URL: url,
      RAYONNE_TEST_ASSISTANTS: documents,
    },
    stdio: ['ignore', log.fd, log.fd],
  });
  const ended = new Promise<void>((done) => {
    running.once('exit', () => done());
    running.once('error', () => done());
  });

  const source = await library();
  const stop = async (): Promise<void> => {
    source.stop();
    running.kill();
    await ended;
    await log.close();
    await rm(folder, { recursive: true });
    await query(server, `DROP DATABASE ${database} WITH (FORCE)`);
  };

  let token: string;
  try {
    await ready(url, () => running.exitCode !== null || running.pid === undefined);
    if ((await readFile(logFile, 'utf-8')).includes('files are stored in S3')) {
      throw new Error('the tests would write in a real storage');
    }
    // Libraries only complete their books if a test asks for it.
    await query(address.href, 'ALTER TABLE libraries ALTER COLUMN completes SET DEFAULT false');
    await query(
      address.href,
      `INSERT INTO app_settings (key, value) VALUES ('bnf_url', '${source.url}'), ('dnb', 'false'),
       ('bne', 'false'), ('open_library', 'false'), ('grand_comics', 'false'),
       ('zdb', 'false'), ('wikidata', 'false')`,
    );
    token = await signIn(url, email, password);
  } catch (error) {
    console.error(await readFile(logFile, 'utf-8'));
    await stop();
    throw error;
  }
  Object.assign(process.env, {
    E2E_URL: url,
    E2E_EMAIL: email,
    E2E_PASSWORD: password,
    E2E_TOKEN: token,
    E2E_CALIBRE_DIR: calibre,
  });
  return stop;
}

/**
 * Once for all the accounts that tests create: the server limits how often one account
 * signs in.
 */
async function signIn(url: string, email: string, password: string): Promise<string> {
  const answer = await fetch(`${url}/api/auth/login`, {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ email, password }),
  });
  if (!answer.ok) throw new Error(`the administrator cannot sign in: ${answer.status}`);
  return ((await answer.json()) as { token: string }).token;
}

async function ready(url: string, stopped: () => boolean): Promise<void> {
  for (let tries = 0; tries < 300; tries++) {
    if (stopped()) throw new Error('the server stopped');
    const answer = await fetch(`${url}/api/health`).catch(() => null);
    if (answer?.ok) return;
    await new Promise((done) => setTimeout(done, 200));
  }
  throw new Error('the server does not answer');
}
