import {imageOverlay,latLngBounds,point} from 'leaflet';
import type {ImageOverlay,Map as LeafletMap} from 'leaflet';
import {placesApi,STREET_TILES_MIN_ZOOM} from './places-api';

type Tile={key:string;z:number;x:number;y:number;wrappedX:number};

/** Issue requests only after movement ends, with no tile buffer or prefetch. */
export function visibleTiles(map:LeafletMap,onFailure:(failed:boolean)=>void,covered:(z:number,x:number,y:number)=>boolean){
  const layers=new Map<string,{url:string;image:ImageOverlay}>();
  const jobs=new Map<string,Promise<void>>();
  let visible=new Map<string,Tile>();
  let queue:Tile[]=[];
  let paused=true;

  function remove(key:string){
    const tile=layers.get(key);
    if(!tile)return;
    tile.image.remove();
    URL.revokeObjectURL(tile.url);
    layers.delete(key);
  }

  function drain(){
    while(!paused&&jobs.size<4&&queue.length){
      const tile=queue.shift()!;
      if(layers.has(tile.key)||jobs.has(tile.key))continue;
      const job=placesApi.tile(tile.z,tile.wrappedX,tile.y).then(bytes=>{
        if(!visible.has(tile.key))return;
        const url=URL.createObjectURL(new Blob([bytes],{type:'image/png'}));
        const northWest=map.unproject(point(tile.x*256,tile.y*256),tile.z);
        const southEast=map.unproject(point((tile.x+1)*256,(tile.y+1)*256),tile.z);
        const image=imageOverlay(url,latLngBounds(northWest,southEast),{pane:'places-raster',interactive:false,alt:''}).addTo(map);
        layers.set(tile.key,{url,image});
      }).catch(()=>{
        if(visible.has(tile.key)){
          paused=true;
          onFailure(true);
        }
      }).finally(()=>{
        jobs.delete(tile.key);
        drain();
      });
      jobs.set(tile.key,job);
    }
  }

  function pause(){
    paused=true;
    visible.clear();
    queue=[];
  }

  function update(enabled:boolean){
    pause();
    const z=map.getZoom();
    const bounds=map.getPixelBounds();
    const world=2**z;
    if(enabled&&z>=STREET_TILES_MIN_ZOOM){
      for(let y=Math.max(0,Math.floor(bounds.min!.y/256));y<Math.min(world,Math.ceil(bounds.max!.y/256));y++){
        for(let x=Math.floor(bounds.min!.x/256);x<Math.ceil(bounds.max!.x/256);x++){
          const wrappedX=(x%world+world)%world;
          if(covered(z,wrappedX,y))continue;
          const key=`${z}/${x}/${y}`;
          visible.set(key,{key,z,x,y,wrappedX});
        }
      }
    }
    for(const key of layers.keys())if(!visible.has(key))remove(key);
    onFailure(false);
    const center=bounds.getCenter().divideBy(256);
    const distance=(tile:Tile)=>Math.abs(tile.x+.5-center.x)+Math.abs(tile.y+.5-center.y);
    queue=[...visible.values()].sort((a,b)=>distance(a)-distance(b));
    paused=false;
    drain();
  }

  async function stop(){
    pause();
    for(const key of layers.keys())remove(key);
    await Promise.all(jobs.values());
  }

  return {pause,update,stop};
}
