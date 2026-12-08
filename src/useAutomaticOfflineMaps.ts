import {useEffect,useRef,useState} from 'react';
import {activeDownload,useOfflineMaps} from './OfflineMaps';
import {OFFLINE_EDGE,installedBounds,offlineMaps} from './offline-maps-api';
import type {OfflineRegion,OfflineSuggestion} from './offline-maps-api';
import type {MapView,PlaceQuery} from './places-api';

const PREF='photo-roll-auto-offline-maps';
const EXCLUDED='photo-roll-excluded-offline-maps';
const CELL_SPAN=8; // Eight z14 tiles across one z11 cell.
const RETRY_DELAY=5*60_000;

function cellFor({cell_x,cell_y}:OfflineSuggestion){
  const x=cell_x*CELL_SPAN;
  const y=cell_y*CELL_SPAN;
  return {x,end_x:x+CELL_SPAN,y,end_y:y+CELL_SPAN};
}

function covered(cell:ReturnType<typeof cellFor>,regions:OfflineRegion[]){
  return regions.some(({area})=>area.y<=cell.y&&area.end_y>=cell.end_y&&
    [cell.x,cell.x+OFFLINE_EDGE].some(x=>area.x<=x&&area.end_x>=x+CELL_SPAN));
}

function excludedAreas():string[]{
  try{return JSON.parse(localStorage.getItem(EXCLUDED)??'[]');}
  catch{return [];}
}

export function useAutomaticOfflineMaps(
  model:ReturnType<typeof useOfflineMaps>,view:MapView|null,queryKey:string,revision:number,paused:boolean,
){
  const [enabled,setEnabled]=useState(()=>localStorage.getItem(PREF)!=='false');
  const [suggestions,setSuggestions]=useState<{key:string;items:OfflineSuggestion[]} | null>(null);
  const [connected,setConnected]=useState(navigator.onLine);
  const [retryAt,setRetryAt]=useState(0);
  const attempted=useRef(new Set<string>());
  const currentAutomatic=useRef<string|null>(null);
  const latest=useRef(model);
  latest.current=model;
  const requestKey=view?JSON.stringify({...JSON.parse(queryKey),bounds:view.bounds}):null;
  const busy=model.sending||activeDownload(model.status);

  useEffect(()=>{
    const change=()=>setConnected(navigator.onLine);
    window.addEventListener('online',change);
    window.addEventListener('offline',change);
    return ()=>{window.removeEventListener('online',change);window.removeEventListener('offline',change);};
  },[]);

  useEffect(()=>{
    if(!enabled||!requestKey)return;
    let active=true;
    const timer=setTimeout(()=>{
      const query:PlaceQuery=JSON.parse(requestKey);
      void offlineMaps.suggestions(query,true).then(items=>{if(active)setSuggestions({key:requestKey,items});}).catch(()=>{});
    },450);
    return ()=>{active=false;clearTimeout(timer);};
  },[enabled,requestKey,revision]);

  const status=model.status;
  useEffect(()=>{
    if(!status||activeDownload(status)||!currentAutomatic.current)return;
    if(status.region_id!==currentAutomatic.current)return;
    if(status.phase==='failed'){
      attempted.current.delete(status.region_id);
      setRetryAt(Date.now()+RETRY_DELAY);
    }
    currentAutomatic.current=null;
  },[status]);

  useEffect(()=>{
    if(!retryAt)return;
    const timer=setTimeout(()=>setRetryAt(0),Math.max(0,retryAt-Date.now()));
    return ()=>clearTimeout(timer);
  },[retryAt]);

  useEffect(()=>{
    if(!enabled||!connected||busy||paused||!requestKey||suggestions?.key!==requestKey||!model.library||retryAt)return;
    const excluded=excludedAreas();
    const next=suggestions.items.map(suggestion=>{
      const cell=cellFor(suggestion);
      const id=`${cell.x}-${cell.end_x}-${cell.y}-${cell.end_y}-auto`;
      return {id,cell,title:suggestion.name};
    }).find(({id,cell})=>!attempted.current.has(id)&&!excluded.includes(id)&&!covered(cell,model.regions));
    if(!next)return;
    const timer=setTimeout(()=>{
      attempted.current.add(next.id);
      currentAutomatic.current=next.id;
      // Move just inside the tile edges so floating-point roundoff cannot expand the package.
      const epsilon=1e-8;
      const {west,east,north,south}=installedBounds(next.cell);
      void latest.current.start({title:next.title,bounds:{west:west+epsilon,east:east-epsilon,
        north:north-epsilon,south:south+epsilon}},true).then(started=>{
        if(started)return;
        currentAutomatic.current=null;
        attempted.current.delete(next.id);
        setRetryAt(Date.now()+RETRY_DELAY);
      });
    },350);
    return ()=>clearTimeout(timer);
  },[busy,connected,enabled,model.library,model.regions,paused,retryAt,requestKey,suggestions]);

  return {enabled,toggle(value:boolean){
    localStorage.setItem(PREF,String(value));
    setEnabled(value);
    if(!value&&currentAutomatic.current)void latest.current.cancel();
  },exclude(id:string){
    localStorage.setItem(EXCLUDED,JSON.stringify([...new Set([...excludedAreas(),id])].slice(-256)));
  }};
}
