import { execFileSync } from 'node:child_process';
import { copyFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const cwd = fileURLToPath(new URL('.', import.meta.url));
// The release addon must not inherit its build host's glibc version.
const linux = process.argv.includes('--linux-x64');
const command = linux ? ['zigbuild', '--target', 'x86_64-unknown-linux-gnu.2.28'] : ['build'];
const artifacts = execFileSync('cargo', [...command, '--locked', '--release', '--message-format=json', '-p', 'bulkcrawl-node'], {
  cwd,
  env: linux ? { ...process.env, CARGO_PROFILE_RELEASE_LTO: 'thin' } : process.env,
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
