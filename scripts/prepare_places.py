"""Build the offline GeoNames cities5000 subset; never reads user photographs."""
import datetime, hashlib, io, json, sqlite3, urllib.request, zipfile
from pathlib import Path

out = Path(__file__).resolve().parents[1] / 'assets' / 'places'
out.mkdir(parents=True, exist_ok=True)
url = 'https://download.geonames.org/export/dump/cities5000.zip'
source_cache=out.parents[1]/'artifacts/gallery-filters/geonames-source'
source_cache.mkdir(parents=True,exist_ok=True)
archive=source_cache / 'cities5000.zip'
if not archive.exists():
    import subprocess
    subprocess.run(['curl.exe','-L','--retry','2','--max-time','180','-o',str(archive),url],check=True)
raw=archive.read_bytes()
db = out / 'geonames.build.sqlite'
if db.exists():
    raise SystemExit('Refusing to overwrite existing versioned dictionary')
con = sqlite3.connect(db)
con.executescript('CREATE TABLE cities(id INTEGER PRIMARY KEY,name TEXT NOT NULL,search TEXT NOT NULL,lat REAL,lon REAL,country TEXT); CREATE VIRTUAL TABLE spatial USING rtree(id,min_lat,max_lat,min_lon,max_lon);')
rows = []
for line in zipfile.ZipFile(io.BytesIO(raw)).read('cities5000.txt').decode('utf-8').splitlines():
    f = line.split('\t')
    aliases=[n for n in f[3].split(',') if any('\u0400' <= c <= '\u052f' for c in n)]
    search=' '.join(dict.fromkeys([f[1].casefold(),f[2].casefold()]+[n.casefold() for n in aliases]))
    rows.append((int(f[0]), f[1], search, float(f[4]), float(f[5]), f[8]))
con.executemany('INSERT INTO cities VALUES(?,?,?,?,?,?)', rows)
con.executemany('INSERT INTO spatial VALUES(?,?,?,?,?)', [(r[0],r[3],r[3],r[4],r[4]) for r in rows])
con.commit()
con.execute('VACUUM')
con.close()
db.replace(out/'geonames.sqlite')
db=out/'geonames.sqlite'
(out / 'LICENSE-GeoNames.txt').write_text('GeoNames cities5000 — https://www.geonames.org/\nSource: '+url+'\nLicense: Creative Commons Attribution 4.0 https://creativecommons.org/licenses/by/4.0/\nPhoto Roll subset: names, alternate-name search, coordinates, country, SQLite R-Tree.\nNearest populated place within 100 km is an approximation, not an address or boundary.\nData provided as is, without warranty of accuracy or completeness.\n', encoding='utf-8')
manifest = dict(source=url,retrieved_utc=datetime.datetime.now(datetime.timezone.utc).isoformat(),source_sha256=hashlib.sha256(raw).hexdigest(),rows=len(rows),bytes=db.stat().st_size,sha256=hashlib.sha256(db.read_bytes()).hexdigest())
(out / 'manifest.json').write_text(json.dumps(manifest,indent=2),encoding='utf-8')
print(json.dumps(manifest))
