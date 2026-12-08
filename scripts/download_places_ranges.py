"""Resume the public dataset in small ranges on connections that stall on large bodies."""
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import urllib.request, json, time,subprocess
root=Path('artifacts/gallery-filters/geonames-source');root.mkdir(parents=True,exist_ok=True)
url='https://download.geonames.org/export/dump/cities5000.zip'
head=subprocess.run(['curl.exe','-sS','--max-time','15','-D','-','-o','NUL','-H','Range: bytes=0-0',url+'?size=2'],capture_output=True,check=True).stdout.decode()
total=int(next(s for s in head.splitlines() if s.lower().startswith('content-range:')).split('/')[-1])
chunk=16384
parts=root/'download-parts';parts.mkdir(exist_ok=True)
def fetch(start):
    end=min(total-1,start+chunk-1);p=parts/str(start)
    if p.exists() and p.stat().st_size==end-start+1:return
    for attempt in range(4):
        try:
            run=subprocess.run(['curl.exe','-sS','--max-time','15','-H',f'Range: bytes={start}-{end}',url+f'?part={start}'],capture_output=True,check=True)
            data=run.stdout
            assert len(data)==end-start+1
            p.write_bytes(data);return
        except Exception:
            if attempt==3:raise
            time.sleep(.2)
with ThreadPoolExecutor(max_workers=8) as pool:list(pool.map(fetch,range(0,total,chunk)))
with (root/'cities5000.zip').open('wb') as f:
    for start in range(0,total,chunk):f.write((parts/str(start)).read_bytes())
print(json.dumps({'downloaded_bytes':total,'parts':len(list(parts.iterdir()))}))
