"""Build and install the wheel in a fresh venv; never publishes or uses credentials."""
import json, pathlib, shutil, subprocess, sys, tempfile, venv, zipfile
from package_smoke import check_example
from release_files import checksum
ROOT=pathlib.Path(__file__).resolve().parents[1]
(ROOT/'reports').mkdir(exist_ok=True)
binding=ROOT/'bindings/python'
for name in ['README.md','LICENSE','THIRD_PARTY_NOTICES.md']:
    shutil.copy2(ROOT/"docs/bindings.md" if name=="README.md" else ROOT/name,binding/name)
shutil.copytree(ROOT/'licenses',binding/'licenses',dirs_exist_ok=True)
with tempfile.TemporaryDirectory(prefix='bulkcrawl-wheel-') as folder:
    stage=pathlib.Path(folder)
    wheels=stage/'wheels'
    subprocess.run([sys.executable,'-m','maturin','build','--manifest-path',str(binding/'Cargo.toml'),'--release','--locked','--out',str(wheels)],cwd=ROOT,check=True)
    archives=list(wheels.glob('*.whl'))
    if len(archives)!=1:raise RuntimeError('Expected exactly one host wheel')
    with zipfile.ZipFile(archives[0]) as wheel:
        names=wheel.namelist()
        expected=[str(p.relative_to(ROOT)).replace('\\','/') for p in (ROOT/'licenses').rglob('*') if p.is_file()]
        missing=[]
        for name in expected:
            matches=[entry for entry in names if entry.endswith('/licenses/'+name)]
            if len(matches)!=1 or wheel.read(matches[0])!=(ROOT/name).read_bytes():
                missing.append(name)
        extra=[entry for entry in names if '/licenses/licenses/' in entry and entry.split('/licenses/',1)[1] not in expected]
        if extra:raise RuntimeError(f'Unexpected wheel notices: {extra[:10]}')
        if missing:raise RuntimeError(f'Wheel omits dependency notices: {missing[:10]}')
    env=stage/'installed';venv.EnvBuilder(with_pip=True).create(env)
    python=env/('Scripts/python.exe' if sys.platform=='win32' else 'bin/python')
    subprocess.run([str(python),'-m','pip','install','--disable-pip-version-check',str(archives[0])],cwd=stage,check=True)
    subprocess.run([str(python),'-I','-c','''
import asyncio, sys
from bulkcrawl import BulkCrawl, AsyncBulkCrawl, SelfHosted, AsyncSelfHosted, BulkcrawlCloud, AsyncBulkcrawlCloud, types
assert 'bulkcrawl._native' not in sys.modules
from bulkcrawl import bulkcrawl
asyncio.run(bulkcrawl().close())
'''],cwd=stage,check=True)
    check_example(stage,[str(python),'-I'],'stream.py')
    (ROOT/'dist').mkdir(exist_ok=True)
    archive=ROOT/'dist'/archives[0].name;shutil.copy2(archives[0],archive)
    (ROOT/'reports/python-package-check.json').write_text(json.dumps({'archive':str(archive),'sha256':checksum(archive),'installedPublicEntryPoint':True,'streamedExamplePages':2,'published':False,'noticeFilesVerified':len(expected)},indent=2)+'\n')
    print(archive)
