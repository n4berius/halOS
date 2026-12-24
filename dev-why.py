# Trial only: which files make a layer of the new image differ from the old one's.
import json, subprocess, sys, tarfile, io, collections
def layers(d):
    ix = json.load(open(f'{d}/index.json'))
    blob = lambda g: f'{d}/blobs/' + g.replace(':', '/')
    m = json.load(open(blob(ix['manifests'][0]['digest'])))
    return {l['digest']: (l['size'], blob(l['digest'])) for l in m['layers']}
def read(path):
    p = subprocess.Popen(['zstd', '-dc', path], stdout=subprocess.PIPE)
    out = {}
    with tarfile.open(fileobj=p.stdout, mode='r|') as t:
        for e in t:
            import hashlib
            h = hashlib.sha256(t.extractfile(e).read()).hexdigest()[:12] if e.isreg() else e.linkname
            x = {k: v for k, v in e.pax_headers.items() if k.startswith('SCHILY')}
            out[e.name] = dict(type=e.type, mode=e.mode, own=(e.uid, e.gid), size=e.size, mtime=int(e.mtime), data=h, xattr=str(sorted(x.items())))
    p.wait()
    return out
a, b = layers(sys.argv[1]), layers(sys.argv[2])
old = [(d, read(f)) for d, (s, f) in a.items() if d not in b]
new = sorted(((s, d, read(f)) for d, (s, f) in b.items() if d not in a), key=lambda x: -x[0])
where = {n: i for i, (d, fs) in enumerate(old) for n, v in fs.items() if v['type'] != tarfile.DIRTYPE}
kinds = collections.Counter(); mb = collections.Counter()
for n, (s, d, fs) in enumerate(new):
    votes = collections.Counter(where[f] for f in fs if f in where)
    o = old[votes.most_common(1)[0][0]][1] if votes else {}
    why = collections.Counter(); ex = {}
    for f in fs.keys() | o.keys():
        x, y = o.get(f), fs.get(f)
        if x is None or y is None:
            ks = ['added' if x is None else 'gone']
        else:
            ks = [k for k in x if x[k] != y[k]]
        for k in ks:
            t = ('dir ' if (y or x)['type'] == tarfile.DIRTYPE else 'file ') + k
            why[t] += 1; ex.setdefault(t, (f, x and x.get(k), y and y.get(k)))
    key = ', '.join(sorted(why)) or 'only the order'
    kinds[key] += 1; mb[key] += s / 1e6
    if n < 12:
        print(f'WHY {s/1e6:.1f} MB, {len(fs)} entries:', dict(why))
        for t, e in ex.items(): print('WHY      ', t, *[str(z)[:160] for z in e])
for k, n in kinds.most_common(): print(f'WHYSUM {n} layers, {mb[k]:.0f} MB: {k}')
