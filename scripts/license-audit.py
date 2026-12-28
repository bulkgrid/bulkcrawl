"""Inventory host-target dependency licenses; optionally retrieve missing notices
from the exact upstream commit recorded in each downloaded crate. Never publishes.
"""
import tarfile, concurrent.futures, hashlib, json, pathlib, re, shutil, subprocess, sys, tomllib
ROOT=pathlib.Path(__file__).resolve().parents[1]
host=next(line.split(': ',1)[1] for line in subprocess.check_output(['rustc','-vV'],text=True).splitlines() if line.startswith('host: '))
targets=[host]
if '--matrix' in sys.argv:
    targets=sorted(set(targets+['x86_64-unknown-linux-gnu','x86_64-pc-windows-msvc','aarch64-apple-darwin','x86_64-apple-darwin']))
packages={}
by_target={}
for target in targets:
    data=json.loads(subprocess.check_output(['cargo','metadata','--locked','--format-version','1','--filter-platform',target],cwd=ROOT,text=True))
    by_target[target]=len(data['packages'])
    packages.update({package['id']:package for package in data['packages']})
rows=[];missing=[];sources=[];jobs={}
(ROOT/'reports').mkdir(exist_ok=True)
provenance=ROOT/'licenses/upstream-notices.json'
prior_file=provenance if provenance.exists() else ROOT/'reports/license-files-check.json'
checksums={(p['name'],p['version']):p['checksum'] for p in tomllib.loads((ROOT/'Cargo.lock').read_text())['package'] if 'checksum' in p}
archives=[]
# Preserve original source, including inline notices, even when the crate
# omits a top-level license. Standard texts are identified separately.
fallback={('fxhash','0.2.1'):'Apache-2.0',('mac','0.1.1'):'Apache-2.0',('sptr','0.3.2'):'Apache-2.0',('selectors','0.31.0'):'MPL-2.0'}
# These upstream trees have no top-level license file. The fxhash revision
# matches Cargo.toml.orig, lib.rs, bench.rs and README.md byte-for-byte.
# Never apply the source-based notice to a different crate checksum.
evidence={
    'fxhash':('537570af68de22d2f4bbdd5bee5d6e07268e6f42','c31b6d751ae2c7f11320402d34e41349dd1016f8d5d45e48c4312bc8625af50c','Apache-2.0/MIT','lib.rs',9),
    'mac':('66afc663b68a65633ea165c742b5a9c6734581c2','c41e0c4fef86961ac6d6f8a82609f55f31b05e4fce149ac5710e439df7619ba4','MIT/Apache-2.0','README.md',-3),
    'selectors':('7f8df16fddb15b6ac9097f8ab25caffff1a7095e','5685b6ae43bfcf7d2e7dfcfb5d8e8f61b46442c902531e41a32a9a8bf0ee0fb6','MPL-2.0','lib.rs',3),
    'sptr':('e59792814876b4948279ec3121921fbe827b1077','3b9b39299b249ad65f3b7e96443bad61c02ca5cd3589f46cb6d610a0fd6c0d6a','MIT OR Apache-2.0','Cargo.toml.orig',7),
}
source_notices=[]
def source_notice(target,row,archive,digest):
    name,version=row['name'],row['version']
    revision,expected,expression,member,lines=evidence[name]
    if digest!=expected or row['license']!=expression:
        raise ValueError(f'Unreviewed source or declaration for {name}')
    with tarfile.open(archive,'r:gz') as package:
        prefix=f'{name}-{version}/'
        meta=tomllib.loads(package.extractfile(prefix+'Cargo.toml').read().decode())['package']
        if (meta['name'],meta['version'],meta['license'])!=(name,version,expression):
            raise ValueError(f'Unexpected manifest for {name}')
        contents=package.extractfile(prefix+member).read().decode().strip().splitlines()
        excerpt='\n'.join(contents[:lines] if lines>0 else contents[lines:])
    repository=meta['repository'].removesuffix('.git')
    url=f'{repository}/tree/{revision}'
    selected=fallback[(name,version)]
    authors=', '.join(meta.get('authors',[]))
    notice=[f'{name} {version}',url]
    if authors:notice.append('Authors listed by Cargo: '+authors)
    notice.extend(['Declared license: '+expression,'Bundled terms: ../../sources/'+selected+'.txt',
                   'Unmodified source: ../../sources/'+archive.name,'SHA-256: '+digest,
                   '',f'From {member}:',excerpt])
    (target/'SOURCE-NOTICE.txt').write_bytes(('\n'.join(notice)+'\n').encode())
    source_notices.append(dict(package=name,version=version,tree=url,member=member,sha256=digest))
def bundle_source(directory,row):
    key=row['name'],row['version']
    filename=directory.name+'.crate'
    archive=directory.parents[2]/'cache'/directory.parent.name/filename
    digest=hashlib.sha256(archive.read_bytes()).hexdigest()
    if digest!=checksums[key]:raise ValueError(f'Unexpected checksum for {filename}')
    output=ROOT/'licenses/sources'/filename
    output.parent.mkdir(exist_ok=True)
    shutil.copyfile(archive,output)
    if key in fallback:source_notice(ROOT/'licenses/dependencies'/directory.name,row,archive,digest)
    archives.append({'archive':filename,'sha256':digest,'declaredLicense':row['license'],'licenseText':fallback.get(key,'MPL-2.0'),'repository':row['repository']})
prior={(item['package'],item['version']):item for item in json.loads(prior_file.read_text()).get('upstreamNotices',[])} if prior_file.exists() else {}
for package in sorted(packages.values(),key=lambda item:item['id']):
    row={key:package[key] for key in ['name','version','license','source','repository']};rows.append(row)
    if not package['source']:continue
    directory=pathlib.Path(package['manifest_path']).parent
    target=ROOT/'licenses/dependencies'/f"{package['name']}-{package['version']}";target.mkdir(parents=True,exist_ok=True)
    if row['license']=='MPL-2.0' or (row['name'],row['version']) in fallback:
        bundle_source(directory,row)
    files=[p for p in directory.iterdir() if p.is_file() and p.name.upper().startswith(('LICENSE','LICENCE','COPYING','NOTICE','UNLICENSE'))]
    for file in files:shutil.copy2(file,target/file.name)
    if files or (row["name"],row["version"]) in fallback:continue
    old=prior.get((row['name'],row['version']))
    if old and all((target/url.rsplit('/',1)[-1]).is_file() for url in old['urls']):sources.append(old);continue
    vcs=directory/'.cargo_vcs_info.json'
    sha=json.loads(vcs.read_text()).get('git',{}).get('sha1','') if vcs.exists() else ''
    # Immutable upstream commit resolved from the release tag via git ls-remote.
    if not sha and (row['name'],row['version'])==('mac','0.1.1'):
        sha='66afc663b68a65633ea165c742b5a9c6734581c2'
    repo=(package.get('repository') or '').removesuffix('.git')
    if '--fetch-missing' in sys.argv and re.fullmatch(r'[0-9a-f]{40}',sha) and re.fullmatch(r'https://github.com/[\w.-]+/[\w.-]+',repo):
        jobs.setdefault((repo,sha),[]).append((target,row))
    else:missing.append(row)
def retrieve(item):
    (repo,sha),packages=item;found=[]
    for name in ['LICENSE','LICENSE-MIT','LICENSE-APACHE','LICENSE.md','LICENSE.txt','COPYING','LICENSE-MPL-2.0','UNLICENSE']:
        url=repo.replace('https://github.com/','https://raw.githubusercontent.com/')+f'/{sha}/{name}'
        try:
            body=subprocess.check_output(['curl','--fail','--location','--silent','--show-error','--max-time','8',url],stderr=subprocess.PIPE)
            if len(body)>200000:continue
            text=body.decode('utf-8')
            if not any(word in text.lower() for word in ['permission','license','licence','copyright']):continue
        except Exception:continue
        for target,row in packages:(target/name).write_bytes(body)
        found.append(url)
    return packages,found
with concurrent.futures.ThreadPoolExecutor(max_workers=6) as executor:
    for packages,found in executor.map(retrieve,jobs.items()):
        for target,row in packages:
            if found:sources.append({'package':row['name'],'version':row['version'],'urls':found})
            else:missing.append(row)
for code,path in [('Apache-2.0','anyhow-1.0.104/LICENSE-APACHE'),('MPL-2.0','cssparser-0.35.0/LICENSE')]:
    terms=(ROOT/'licenses/dependencies'/path).read_bytes()
    expected={'Apache-2.0':'62c7a1e35f56406896d7aa7ca52d0cc0d272ac022b5d2796e7d6905db8a3636a',
              'MPL-2.0':'fab3dd6bdab226f1c08630b1dd917e11fcb4ec5e1e020e2c16f83a0a13863e85'}
    if hashlib.sha256(terms).hexdigest()!=expected[code]:raise ValueError(f'Unexpected terms for {code}')
    (ROOT/'licenses/sources'/f'{code}.txt').write_bytes(terms)
(ROOT/'licenses/sources/manifest.json').write_bytes((json.dumps(sorted(archives,key=lambda r:r['archive']),indent=2)+'\n').encode())
provenance.write_bytes((json.dumps({'upstreamNotices':sources},indent=2)+'\n').encode())
report={'target':host,'packageCountsByTarget':by_target,'packages':rows,'missingDeclarations':[r for r in rows if not r['license']]}
(ROOT/'reports/dependency-licenses.json').write_text(json.dumps(report,indent=2)+'\n')
(ROOT/'reports/license-files-check.json').write_text(json.dumps({'filesCopied':sum(p.is_file() for p in (ROOT/'licenses/dependencies').rglob('*')),'sourceNotices':source_notices,'missingTopLevelLicenseFile':[r['package']+' '+r['version'] for r in source_notices]+[r['name']+' '+r['version'] for r in missing],'unresolved':[r['name']+' '+r['version'] for r in missing],'upstreamNotices':sources},indent=2)+'\n')
print(json.dumps({'packages':len(rows),'upstreamNotices':len(sources),'sourceNotices':len(source_notices),'unresolved':[r['name']+' '+r['version'] for r in missing]}))

if report['missingDeclarations'] or (missing and '--strict' in sys.argv):
    sys.exit('Distribution review required for missing declarations or notices')
