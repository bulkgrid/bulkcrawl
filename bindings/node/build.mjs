import { execFileSync } from 'node:child_process';
import { copyFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const cwd = fileURLToPath(new URL('.', import.meta.url));
const artifacts = execFileSync('cargo', ['build', '--locked', '--release', '--message-format=json', '-p', 'bulkcrawl-node'], {
  cwd,
  encoding: 'utf8',
  stdio: ['ignore', 'pipe', 'inherit'],
  maxBuffer: 32 * 1024 * 1024,
});
const library = artifacts.trim().split('\n').map(line => JSON.parse(line))
  .find(item => item.reason === 'compiler-artifact' && item.target.name === 'bulkcrawl_node')
  ?.filenames.find(file => /\.(dll|dylib|so)$/.test(file));
if (!library) {
  throw new Error('Cargo did not produce the crawler native addon');
}
copyFileSync(library, new URL('./bulkcrawl.node', import.meta.url));
