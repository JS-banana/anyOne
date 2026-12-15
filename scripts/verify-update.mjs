// Verify the exact bytes Sparkle signs, including the XML declaration and warning.
// The Linux publish job has the app's public key, never the signing key.
import { createPublicKey, verify } from 'node:crypto';
import { readFileSync } from 'node:fs';

const [feed, archive] = process.argv.slice(2);
const [publicKey, zipSignature] = JSON.parse(readFileSync(0, 'utf8'));
const key = createPublicKey({
  key: { kty: 'OKP', crv: 'Ed25519', x: Buffer.from(publicKey, 'base64').toString('base64url') },
  format: 'jwk',
});
const xml = readFileSync(feed);
const end = xml.lastIndexOf('<!-- sparkle-signatures:');
const trailer = /^<!-- sparkle-signatures:\nedSignature: ([A-Za-z0-9+/]{86}==)\nlength: (\d+)\n-->\n?$/;
const match = trailer.exec(xml.subarray(end).toString('utf8'));
if (
  end <= 0 ||
  !match ||
  Number(match[2]) !== end ||
  !verify(null, xml.subarray(0, end), key, Buffer.from(match[1], 'base64'))
) {
  throw new Error('Invalid signed Sparkle feed');
}
if (!verify(null, readFileSync(archive), key, Buffer.from(zipSignature, 'base64'))) {
  throw new Error('Invalid Sparkle archive signature');
}
