#!/usr/bin/env node
// Writes SHA256SUMS.txt for the given files and signs it with Ed25519.
// The private key comes from --key <pem> or the SIGNING_KEY environment variable.
import { createHash, createPrivateKey, sign } from 'node:crypto';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { basename, join } from 'node:path';

const args = process.argv.slice(2);
let keyPath = null;
let out = '.';
const files = [];
for (let i = 0; i < args.length; i++) {
  if (args[i] === '--key') keyPath = args[++i];
  else if (args[i] === '--out') out = args[++i];
  else files.push(args[i]);
}
const pem = keyPath ? readFileSync(keyPath, 'utf8') : process.env.SIGNING_KEY;
if (!pem) {
  console.error('No signing key: pass --key <pem> or set SIGNING_KEY.');
  process.exit(1);
}
if (files.length === 0) {
  console.error('Usage: sign-release.mjs [--key key.pem] [--out dir] <file>...');
  process.exit(1);
}
const lines = files
  .map((file) => {
    const hash = createHash('sha256').update(readFileSync(file)).digest('hex');
    return `${hash}  ${basename(file)}`;
  })
  .sort((a, b) => a.slice(66).localeCompare(b.slice(66)));
const manifest = Buffer.from(lines.join('\n') + '\n', 'utf8');
const signature = sign(null, manifest, createPrivateKey(pem)).toString('hex');
mkdirSync(out, { recursive: true });
writeFileSync(join(out, 'SHA256SUMS.txt'), manifest);
writeFileSync(join(out, 'SHA256SUMS.sig'), signature + '\n');
console.log(manifest.toString().trim());
