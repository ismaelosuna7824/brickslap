#!/usr/bin/env node
// Checks SHA256SUMS.txt and SHA256SUMS.sig against the public key and the files.
// Usage: verify-release.mjs <release-key.txt> <dir with SHA256SUMS.* and the files>
import { createHash, createPublicKey, verify } from 'node:crypto';
import { existsSync, readFileSync } from 'node:fs';
import { join } from 'node:path';

const [keyFile, dir = '.'] = process.argv.slice(2);
if (!keyFile) {
  console.error('Usage: verify-release.mjs <release-key.txt> <dir>');
  process.exit(1);
}
const rawKey = Buffer.from(readFileSync(keyFile, 'utf8').trim(), 'hex');
if (rawKey.length !== 32) {
  console.error('The public key must be 32 bytes in hex.');
  process.exit(1);
}
// SPKI prefix for an Ed25519 public key.
const spki = Buffer.concat([Buffer.from('302a300506032b6570032100', 'hex'), rawKey]);
const key = createPublicKey({ key: spki, format: 'der', type: 'spki' });
const manifest = readFileSync(join(dir, 'SHA256SUMS.txt'));
const signature = Buffer.from(readFileSync(join(dir, 'SHA256SUMS.sig'), 'utf8').trim(), 'hex');
if (signature.length !== 64 || !verify(null, manifest, key, signature)) {
  console.error('The signature does not match SHA256SUMS.txt.');
  process.exit(1);
}
let failed = false;
for (const line of manifest.toString('utf8').trim().split('\n')) {
  const match = /^([0-9a-f]{64})  (.+)$/.exec(line);
  if (!match) {
    console.error(`Bad line: ${line}`);
    failed = true;
    continue;
  }
  const [, expected, name] = match;
  const file = join(dir, name);
  if (!existsSync(file)) {
    console.error(`Missing ${name}`);
    failed = true;
    continue;
  }
  const actual = createHash('sha256').update(readFileSync(file)).digest('hex');
  if (actual !== expected) {
    console.error(`${name} does not match its hash.`);
    failed = true;
  }
}
if (failed) process.exit(1);
console.log('Signature and hashes match.');
