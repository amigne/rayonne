import { spawn } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import { existsSync } from 'node:fs';
import { mkdtemp, open, readFile, rm } from 'node:fs/promises';
import { createServer, type AddressInfo } from 'node:net';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { Client } from 'pg';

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
  const logFile = join(folder, 'server.log');
  const log = await open(logFile, 'w');
  // Only what is given here, so that the settings of the developer do not matter.
  const running = spawn(program, [], {
    cwd: folder,
    env: {
      PATH: process.env.PATH,
      DATABASE_URL: address.href,
      RAYONNE_ADMIN_EMAIL: email,
      RAYONNE_ADMIN_PASSWORD: password,
      RAYONNE_BIND: new URL(url).host,
      RAYONNE_MASTER_KEY: randomBytes(32).toString('hex'),
      RAYONNE_STATIC_DIR: site,
      RAYONNE_STORAGE_DIR: join(folder, 'objects'),
    },
    stdio: ['ignore', log.fd, log.fd],
  });
  const ended = new Promise<void>((done) => {
    running.once('exit', () => done());
    running.once('error', () => done());
  });

  const stop = async (): Promise<void> => {
    running.kill();
    await ended;
    await log.close();
    await rm(folder, { recursive: true });
    await query(server, `DROP DATABASE ${database} WITH (FORCE)`);
  };

  try {
    await ready(url, () => running.exitCode !== null || running.pid === undefined);
  } catch (error) {
    console.error(await readFile(logFile, 'utf-8'));
    await stop();
    throw error;
  }
  Object.assign(process.env, { E2E_URL: url, E2E_EMAIL: email, E2E_PASSWORD: password });
  return stop;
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
