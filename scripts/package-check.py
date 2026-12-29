"""Build a reviewable, host-specific npm archive without publishing it.
Run after building the release Node addon. Python wheels use maturin directly.
"""
import json, pathlib, shutil, subprocess, tempfile, os, tarfile
from package_smoke import check_example
from release_files import checksum
ROOT=pathlib.Path(__file__).resolve().parents[1]
(ROOT/'reports').mkdir(exist_ok=True)
OUT=ROOT/'dist'
OUT.mkdir(exist_ok=True)
NPM=shutil.which('npm')
if not NPM:raise RuntimeError('npm is required')
os.environ.setdefault('npm_config_cache',str(pathlib.Path(tempfile.gettempdir())/'bulkcrawl-npm-cache'))
with tempfile.TemporaryDirectory(prefix='bulkcrawl-package-') as temp:
    stage=pathlib.Path(temp)
    package=json.loads((ROOT/'bindings/node/package.json').read_text())
    for name in package['files']:
        shutil.copy2(ROOT/'bindings/node'/name,stage/name)
    for name in ['README.md','LICENSE','THIRD_PARTY_NOTICES.md']:
        shutil.copy2(ROOT/"docs/bindings.md" if name=="README.md" else ROOT/name,stage/name)
    shutil.copytree(ROOT/'licenses',stage/'licenses')
    package['files']+=['README.md','LICENSE','THIRD_PARTY_NOTICES.md','licenses']
    package['scripts']={}
    host=json.loads(subprocess.check_output(['node','-p','JSON.stringify({os:process.platform,cpu:process.arch})'],text=True))
    package['os']=[host['os']]
    package['cpu']=[host['cpu']]
    (stage/'package.json').write_text(json.dumps(package,indent=2)+'\n')
    output=json.loads(subprocess.check_output([NPM,'pack','--json','--pack-destination',str(OUT)],cwd=stage,text=True))
    archive=(OUT/output[0]['filename']).replace(OUT/f"bulkgrid-bulkcrawl-{package['version']}-{host['os']}-{host['cpu']}.tgz")
    expected=[p for p in (ROOT/'licenses').rglob('*') if p.is_file()]
    with tarfile.open(archive,'r:gz') as packed:
        for notice in expected:
            member='package/'+notice.relative_to(ROOT).as_posix()
            extracted=packed.extractfile(member)
            if extracted is None or extracted.read()!=notice.read_bytes():
                raise RuntimeError(f'Package omits or changes notice: {member}')
    # Install the actual packed archive and exercise its exported entry point.
    with tempfile.TemporaryDirectory(prefix='bulkcrawl-install-') as installed:
        subprocess.run([NPM,'install','--ignore-scripts','--no-audit','--no-fund','--offline',str(archive)],cwd=installed,check=True)
        subprocess.run(['node','--input-type=module','-e',"""
            import { BulkCrawl, SelfHosted, BulkcrawlCloud, BulkcrawlError } from '@bulkgrid/bulkcrawl';
            import { strict as assert } from 'node:assert';
            assert.equal(typeof BulkCrawl, 'function');
            assert.equal(typeof SelfHosted, 'function');
            assert.equal(typeof BulkcrawlCloud, 'function');
            assert.equal(typeof BulkcrawlError, 'function');
            await new BulkCrawl().close();
        """],cwd=installed,check=True)
        check_example(installed,['node'],'stream.cjs')
    print(archive)
    (ROOT/'reports/node-package-check.json').write_text(json.dumps({'archive':str(archive),'sha256':checksum(archive),'host':host,'installedPublicEntryPoint':True,'streamedExamplePages':2,'published':False,'noticeFilesVerified':len(expected)},indent=2)+'\n')
